//! Decisions for a reviewed image operation. The host must guard the
//! entire read set through commit, including any missing claim or job.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryAction {
    Review,
    Approve,
}

/// All authority and snapshot inputs come from trusted host state. Validate
/// the actor, grant, source bytes, destination, audience and applicable
/// policy before returning a fresh server snapshot. Never trust a client
/// snapshot or send to a provider from either method.
pub trait DeliveryTransaction: Transaction {
    fn authorize_delivery(
        &self,
        subject: &Subject<'_>,
        action: DeliveryAction,
    ) -> Result<(), Failure>;
    fn review_snapshot(
        &self,
        subject: &Subject<'_>,
    ) -> impl Future<Output = Result<Value, Failure>> + Send;
}

/// This snapshot is for private storage. Only project approved public fields.
pub struct Review {
    pub snapshot: Value,
    pub fingerprint: String,
}

/// Commit the publication change, claim, operation, audit and outbox in one
/// transaction. On replay, return the previously stored operation. A replay
/// has no new writes and never generates a second dispatch.
pub struct DeliveryPlan {
    pub change: Plan,
    pub operation: Value,
    pub outbox: Option<Value>,
}

impl Subject<'_> {
    pub async fn review_image(&self, tx: &impl DeliveryTransaction) -> Result<Review, Failure> {
        tx.authorize_delivery(self, DeliveryAction::Review)?;
        self.review_snapshot(tx).await
    }

    async fn review_snapshot(&self, tx: &impl DeliveryTransaction) -> Result<Review, Failure> {
        self.check_managed(tx).await?;
        let snapshot = tx.review_snapshot(self).await?;
        crate::validate_review(&snapshot).map_err(|_| {
            Failure::new(
                "publication_image_unavailable",
                "A complete server-verified image review is required.",
            )
        })?;
        let p = self.publication;
        if snapshot["publicationId"] != self.scope.publication
            || snapshot["workId"] != self.scope.work
            || safe_integer(&snapshot["workRevision"]) != Some(self.work_revision)
            || safe_integer(&snapshot["configurationRevision"]) != Some(configuration_revision(p)?)
            || snapshot["connectionId"] != p["connectionId"]
            || snapshot["account"] != p["account"]
            || snapshot["remoteBinding"]["remoteId"] != p["remoteId"]
            || (assigned(p, "remoteBinding") && snapshot["remoteBinding"] != p["remoteBinding"])
        {
            return Err(Failure::new(
                "publication_review_stale",
                "Review identity or configuration changed.",
            ));
        }
        Ok(Review {
            fingerprint: fingerprint(&snapshot)?,
            snapshot,
        })
    }

    fn owns_delivery(&self, row: &Value, id: &str) -> bool {
        let op = &row["operation"];
        row["id"] == id
            && row["instanceId"] == self.scope.instance
            && row["creatorId"] == self.scope.creator
            && row["workId"] == self.scope.work
            && row["homeCellId"] == self.scope.home_cell
            && row["dataHomeRegion"] == self.work["dataHomeRegion"]
            && op["operationId"] == id
            && op["publicationId"] == self.scope.publication
            && op["schemaVersion"] == 1
    }

    async fn ensure_idle(&self, tx: &impl Transaction) -> Result<(), Failure> {
        if assigned(self.publication, "activeOperationId") {
            let busy = Failure::new(
                "publication_busy",
                "Resolve the existing Publication operation first.",
            );
            let id = self.publication["activeOperationId"]
                .as_str()
                .filter(|s| valid(s))
                .ok_or(busy)?;
            let row = tx.operation(id).await?.ok_or(busy)?;
            if !self.owns_delivery(&row, id)
                || !matches!(
                    row["operation"]["state"].as_str(),
                    Some("CONFIRMED" | "FAILED" | "CANCELLED")
                )
            {
                return Err(busy);
            }
        }
        Ok(())
    }

    /// Plan a CREATE or UPDATE of the exact image the operator reviewed.
    /// The request key is scoped independently of the content fingerprint.
    pub async fn approve_image(
        &self,
        tx: &impl DeliveryTransaction,
        request_id: &str,
        kind: &str,
        expected_review: &str,
    ) -> Result<DeliveryPlan, Failure> {
        let request = self.request("approval", request_id)?;
        if !matches!(kind, "CREATE" | "UPDATE")
            || !crate::comparison::digest(&json!(expected_review))
        {
            return Err(Failure::new(
                "invalid_request",
                "An exact reviewed operation is required.",
            ));
        }
        tx.authorize_delivery(self, DeliveryAction::Approve)?;
        self.available()?;
        let id = self.scope.publication;
        let input = fingerprint(&json!([self.identity(), id, kind, expected_review]))?;
        let operation_id = key("delivery", &json!([request, input]))?;
        if let Some(claim) = tx.claim(&request).await? {
            if claim["fingerprint"] != input {
                return Err(Failure::new(
                    CONFLICT,
                    "This request ID has different approval inputs.",
                ));
            }
            let incomplete =
                Failure::new(RECONCILE, "The accepted operation receipt is incomplete.");
            if !self.owns(&claim, &request, "approval") || claim["operationId"] != operation_id {
                return Err(incomplete);
            }
            let saved = tx.operation(&operation_id).await?.ok_or(incomplete)?;
            let op = &saved["operation"];
            if !self.owns_delivery(&saved, &operation_id)
                || op["kind"] != kind
                || op["reviewFingerprint"] != expected_review
                || fingerprint(&op["snapshot"])? != expected_review
            {
                return Err(incomplete);
            }
            return Ok(DeliveryPlan {
                change: self.plan(true),
                operation: saved,
                outbox: None,
            });
        }
        if (kind == "UPDATE") != assigned(self.publication, "remoteId") {
            return Err(Failure::new(
                IDENTITY,
                "The operation does not match the current remote binding.",
            ));
        }
        self.ensure_idle(tx).await?;
        let review = self.review_snapshot(tx).await?;
        if review.fingerprint != expected_review {
            return Err(Failure::new(
                "publication_review_stale",
                "The image, metadata or target changed. Review this Publication again.",
            ));
        }
        let mut change = self.plan(false);
        let mut next = self.next()?;
        next["activeOperationId"] = json!(operation_id);
        change.update = Some(next);
        let mut claim = self.claim(&request, "approval", &input);
        claim["operationId"] = json!(operation_id);
        change.claims.push(claim);
        change.audit = Some(self.audit(
            "publication.approved",
            json!({"operationId":operation_id,"reviewFingerprint":expected_review}),
        )?);
        let mut outbox = self.record(&operation_id);
        outbox["creatorId"] = json!(self.scope.creator);
        outbox["workId"] = json!(self.scope.work);
        let mut operation = outbox.clone();
        operation["operation"] = json!({"operationId":operation_id,"publicationId":id,"schemaVersion":1,
            "kind":kind,"state":"PREPARED","snapshot":review.snapshot,
            "reviewFingerprint":expected_review,"fencingGeneration":0});
        outbox["operationId"] = json!(operation_id);
        outbox["publicationId"] = json!(id);
        outbox["state"] = json!("pending");
        Ok(DeliveryPlan {
            change,
            operation,
            outbox: Some(outbox),
        })
    }
}
