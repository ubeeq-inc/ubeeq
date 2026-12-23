use super::*;

/// Connection and identity resolved by the host. Never take these from an
/// image settings body. A remote binding can only describe an existing object.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub connection: &'a str,
    pub account: &'a Value,
    pub expected_work_revision: u64,
    pub remote: Option<&'a Value>,
}

#[derive(Clone, Copy)]
pub enum Preparation<'a> {
    Adopt(Target<'a>),
    Adapt(Target<'a>),
    Move,
}

pub(super) fn validate_copy(copy: &Value) -> Result<(), Failure> {
    let purpose = copy["purpose"].as_str();
    let valid = matches!(
        purpose,
        Some(
            "UNCLASSIFIED"
                | "PUBLIC_PREVIEW"
                | "WORK_SALE"
                | "COLLECTION_FULL"
                | "VOLUME_FULL"
                | "CUSTOM"
        )
    ) && is_identifier(&copy["slotId"])
        && is_identifier(&copy["creationRequestId"])
        && account_ok(&copy["account"])
        && copy.get("context").is_none_or(|ctx| {
            ctx.as_object().is_some_and(|map| {
                map.iter().all(|(key, v)| {
                    matches!(key.as_str(), "collectionId" | "volumeId") && is_identifier(v)
                })
            })
        })
        && (purpose != Some("COLLECTION_FULL") || is_identifier(&copy["context"]["collectionId"]))
        && (purpose != Some("VOLUME_FULL") || is_identifier(&copy["context"]["volumeId"]));
    if !valid {
        return Err(Failure::new(
            IDENTITY,
            "A stable account, slot, creation request and valid purpose/context are required.",
        ));
    }
    Ok(())
}

fn account_ok(account: &Value) -> bool {
    is_identifier(&account["providerNamespace"]) && is_identifier(&account["remoteAccountId"])
}

/// Original creation-request and slot identifiers in the copy repository.
pub fn copy_claim_keys(subject: &Subject<'_>) -> Result<[String; 2], Failure> {
    let p = subject.publication;
    let copy = &p["copy"];
    validate_copy(copy)?;
    let s = subject.scope;
    Ok([
        format!(
            "REQUEST#{}",
            fingerprint(&json!([s.instance, s.creator, copy["creationRequestId"]]))?
        ),
        format!(
            "SLOT#{}",
            fingerprint(&json!([
                s.instance,
                s.creator,
                s.work,
                p["destination"],
                copy["account"],
                copy["slotId"]
            ]))?
        ),
    ])
}

fn adaptation_hash(p: &Value) -> Result<String, Failure> {
    Ok(fingerprint(&json!([
        p["instanceId"],
        p["creatorId"],
        p["workId"],
        p["id"],
        p["copy"],
        p["account"],
        p["connectionId"],
        p["currentTargetKey"]
    ]))?)
}

impl Subject<'_> {
    /// Also used for a replay. A lost assignment, changed principal or
    /// missing copy receipt cannot be bypassed with a previously used ID.
    pub async fn check_managed(&self, tx: &impl Transaction) -> Result<(), Failure> {
        let p = self.publication;
        if assigned(p, "copy") {
            let error = Failure::new(
                RECONCILE,
                "This legacy copy requires explicit product adaptation before execution.",
            );
            validate_copy(&p["copy"])?;
            let policy = &p["executionPolicy"];
            if policy["schemaVersion"] != 1 || !is_identifier(&policy["adaptationReceiptId"]) {
                return Err(error);
            }
            let id = policy["adaptationReceiptId"].as_str().ok_or(error)?;
            let receipt = tx.claim(id).await?.ok_or(error)?;
            if !self.owns(&receipt, id, "adaptation")
                || receipt["fingerprint"] != adaptation_hash(p)?
            {
                return Err(error);
            }
        }
        if p["preparationVersion"] != 1
            || !account_ok(&p["account"])
            || !is_identifier(&p["connectionId"])
        {
            return Err(Failure::new(
                RECONCILE,
                "Publication setup requires verified account and target information.",
            ));
        }
        Ok(())
    }

    /// Adopt an operational record, explicitly adapt an unused copy or move
    /// a prepared target. Apply any required host intent changes alongside
    /// the plan. All earlier reservations survive a move.
    pub async fn prepare(
        &self,
        tx: &impl Transaction,
        kind: Preparation<'_>,
        request_id: &str,
        expected_revision: u64,
        target_key: &str,
        intent: &Value,
    ) -> Result<Plan, Failure> {
        let p = self.publication;
        let scope = self.scope;
        let (prefix, action, conflict) = match kind {
            Preparation::Adopt(_) => (
                "operational-adoption",
                Action::Prepare,
                "Operational adoption settings changed.",
            ),
            Preparation::Adapt(_) => (
                "adaptation-request",
                Action::Adapt,
                "This request ID has different adaptation settings.",
            ),
            Preparation::Move => (
                "target-move",
                Action::Prepare,
                "This target-move request has different choices.",
            ),
        };
        let receipt_id = self.request(prefix, request_id)?;
        let mut input = json!({
            "instanceId": scope.instance,
            "creatorId": scope.creator,
            "workId": scope.work,
            "publicationId": scope.publication,
            "requestId": request_id,
            "expectedPublicationRevision": expected_revision,
            "targetKey": target_key,
            "intent": intent,
        });
        let mut account = &p["account"];
        if let Preparation::Adopt(target) | Preparation::Adapt(target) = kind {
            if !valid(target.connection) || !valid(target_key) || !account_ok(target.account) {
                return Err(Failure::new(
                    "invalid_request",
                    if action == Action::Adapt {
                        "Explicit verified gallery setup is required."
                    } else {
                        "Verified operational target information is required."
                    },
                ));
            }
            account = target.account;
            input["connectionId"] = json!(target.connection);
            input["account"] = account.clone();
            input["expectedWorkRevision"] = json!(target.expected_work_revision);
            if let Some(remote) = target.remote {
                input["remoteBinding"] = remote.clone();
            }
        }
        if !valid(target_key) || !is_identifier(&p["destination"]) || !intent.is_object() {
            return Err(Failure::new(
                "invalid_request",
                "Choose a verified Publication target.",
            ));
        }
        let hash = fingerprint(&input)?;
        self.authorize(tx, action)?;
        if matches!(kind, Preparation::Move) {
            self.check_managed(tx).await?;
        }
        let receipt_kind = if action == Action::Adapt {
            "adaptation"
        } else {
            "preparation"
        };
        if let Some(receipt) = tx.claim(&receipt_id).await? {
            if !self.owns(&receipt, &receipt_id, receipt_kind) || receipt["fingerprint"] != hash {
                return Err(Failure::new(CONFLICT, conflict));
            }
            if !matches!(kind, Preparation::Move) {
                self.check_managed(tx).await?;
            }
            return Ok(self.plan(true));
        }

        match kind {
            Preparation::Adopt(target) => {
                if self.adoption_already_applied(target, expected_revision, target_key)? {
                    return Ok(self.plan(false));
                }
            }
            Preparation::Adapt(target) => self.check_draft(target, expected_revision)?,
            Preparation::Move => self.check_move(tx, expected_revision).await?,
        }
        tx.validate_legacy(self).await?;
        let mut plan = self.plan(false);
        let target_id = self
            .reserve_target(tx, &mut plan, kind, account, target_key, intent)
            .await?;

        let mut next = self.next()?;
        next["currentTargetKey"] = json!(target_key);
        if let Preparation::Adopt(target) | Preparation::Adapt(target) = kind {
            next["creatorId"] = json!(scope.creator);
            next["connectionId"] = json!(target.connection);
            next["account"] = account.clone();
            next["preparationVersion"] = json!(1);
        }
        let (event, payload) = match kind {
            Preparation::Adopt(target) => {
                self.bind_remote(tx, &mut plan, &mut next, target).await?;
                if p.get("imageSelection").is_none() {
                    next["imageSelection"] = inherited_selection();
                    next["configurationRevision"] = json!(configuration_revision(p)?);
                }
                (
                    "publication.operational-adopted",
                    json!({"receiptId":receipt_id,"targetId":target_id}),
                )
            }
            Preparation::Adapt(_) => {
                let id = key("adaptation", &json!([receipt_id, scope.publication]))?;
                next["executionPolicy"] = json!({"schemaVersion":1,"adaptationReceiptId":id});
                plan.claims
                    .push(self.claim(&id, "adaptation", &adaptation_hash(&next)?));
                (
                    "publication.legacy-adapted",
                    json!({"requestId":receipt_id,"adaptationId":id}),
                )
            }
            Preparation::Move => (
                "publication.target-moved",
                json!({"from":p["currentTargetKey"],"to":target_key,"receiptId":receipt_id}),
            ),
        };
        configuration_revision(&next)?;
        let selection = next
            .get("imageSelection")
            .cloned()
            .unwrap_or_else(inherited_selection);
        validate_selection(&selection, &|v| tx.watermark(v))?;
        if !matches!(kind, Preparation::Move) {
            tx.validate_selection(self, &next, &selection)?;
            self.reserve_identity(tx, &mut plan, kind).await?;
        }
        plan.claims
            .push(self.claim(&receipt_id, receipt_kind, &hash));
        plan.audit = Some(self.audit(event, payload)?);
        plan.update = Some(next);
        Ok(plan)
    }

    fn adoption_already_applied(
        &self,
        target: Target<'_>,
        expected_revision: u64,
        target_key: &str,
    ) -> Result<bool, Failure> {
        let p = self.publication;

        if assigned(p, "copy") {
            return Err(Failure::new(
                RECONCILE,
                "A generic copy requires the explicit legacy adaptation command.",
            ));
        }
        if self.publication_revision != expected_revision
            || self.work_revision != target.expected_work_revision
        {
            return Err(Failure::new(
                REVISION,
                "Publication or source changed before adoption.",
            ));
        }
        if assigned(p, "activeOperationId") {
            return Err(Failure::new(
                "publication_busy",
                "Resolve the active operation before adopting this target.",
            ));
        }
        if p["preparationVersion"] == 1 {
            if p["connectionId"] != target.connection
                || p["account"] != *target.account
                || p["currentTargetKey"] != target_key
            {
                return Err(Failure::new(
                    IDENTITY,
                    "An operational target must be moved through explicit review.",
                ));
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn check_draft(&self, target: Target<'_>, expected_revision: u64) -> Result<(), Failure> {
        let p = self.publication;
        if !assigned(p, "copy")
            || assigned(p, "preparationVersion")
            || assigned(p, "executionPolicy")
            || p["status"] != "draft"
            || assigned(p, "remoteId")
            || target.remote.is_some()
            || assigned(p, "activeOperationId")
            || p["copy"]["account"] != *target.account
        {
            return Err(Failure::new(
                RECONCILE,
                "Only an untouched, unbound draft on the verified original account can be adapted.",
            ));
        }
        validate_copy(&p["copy"])?;
        if self.publication_revision != expected_revision
            || self.work_revision != target.expected_work_revision
        {
            return Err(Failure::new(REVISION, "The Work or legacy draft changed."));
        }
        Ok(())
    }

    async fn check_move(
        &self,
        tx: &impl Transaction,
        expected_revision: u64,
    ) -> Result<(), Failure> {
        let p = self.publication;
        let scope = self.scope;
        if assigned(p, "copy") {
            return Err(Failure::new(
                RECONCILE,
                "Retargeting a generic copy requires a new explicit adaptation review.",
            ));
        }
        if self.publication_revision != expected_revision {
            return Err(Failure::new(
                REVISION,
                "The Publication target changed. Reload before moving it.",
            ));
        }
        if assigned(p, "activeOperationId") {
            let busy = Failure::new(
                "publication_busy",
                "Resolve the current delivery before moving its target.",
            );
            let id = p["activeOperationId"]
                .as_str()
                .filter(|id| valid(id))
                .ok_or(busy)?;
            let active = tx.operation(id).await?.ok_or(busy)?;
            let op = &active["operation"];
            if active["instanceId"] != scope.instance
                || active["creatorId"] != scope.creator
                || active["workId"] != scope.work
                || active["homeCellId"] != scope.home_cell
                || op["publicationId"] != scope.publication
                || op["operationId"] != id
                || !matches!(
                    op["state"].as_str(),
                    Some("CONFIRMED" | "FAILED" | "CANCELLED")
                )
            {
                return Err(busy);
            }
        }

        Ok(())
    }

    async fn reserve_target(
        &self,
        tx: &impl Transaction,
        plan: &mut Plan,
        kind: Preparation<'_>,
        account: &Value,
        target_key: &str,
        intent: &Value,
    ) -> Result<String, Failure> {
        let p = self.publication;
        let target_id = key(
            "target",
            &json!([self.identity(), p["destination"], account, target_key]),
        )?;
        if let Some(existing) = tx.claim(&target_id).await? {
            if matches!(kind, Preparation::Adapt(_)) {
                return Err(Failure::new(
                    IDENTITY,
                    "This target is already reserved. Retain or explicitly archive the unused draft.",
                ));
            }
            if !self.owns(&existing, &target_id, "target") || existing["targetKey"] != target_key {
                return Err(Failure::new(
                    IDENTITY,
                    if matches!(kind, Preparation::Move) {
                        "Another Publication reserves this target."
                    } else {
                        "The operational target is reserved by another Publication."
                    },
                ));
            }
        } else {
            let mut claim = self.claim(&target_id, "target", &fingerprint(intent)?);
            claim["targetKey"] = json!(target_key);
            plan.claims.push(claim);
        }
        Ok(target_id)
    }

    async fn bind_remote(
        &self,
        tx: &impl Transaction,
        plan: &mut Plan,
        next: &mut Value,
        target: Target<'_>,
    ) -> Result<(), Failure> {
        let p = self.publication;
        let scope = self.scope;
        let account = target.account;
        if let Some(remote) = target.remote {
            if !assigned(p, "remoteId") {
                return Err(Failure::new(
                    IDENTITY,
                    "An unbound Publication cannot acquire a remote identity during adoption.",
                ));
            }
            if remote["remoteId"] != p["remoteId"]
                || p.get("remoteBinding").is_some_and(|prior| prior != remote)
                || remote["providerNamespace"] != account["providerNamespace"]
                || !["objectType", "ownershipBoundary", "remoteId"]
                    .into_iter()
                    .all(|k| is_identifier(&remote[k]))
            {
                return Err(Failure::new(
                    IDENTITY,
                    "Existing remote publications require their complete original binding.",
                ));
            }
            let id = key("remote", &json!([scope.instance, remote]))?;
            let hash = fingerprint(remote)?;
            if let Some(claim) = tx.claim(&id).await? {
                if !self.owns(&claim, &id, "remote") || claim["fingerprint"] != hash {
                    return Err(Failure::new(
                        IDENTITY,
                        "Another Publication already claims this provider object.",
                    ));
                }
            } else {
                plan.claims.push(self.claim(&id, "remote", &hash));
            }
            next["remoteBinding"] = remote.clone();
        } else if assigned(p, "remoteId") || assigned(p, "remoteBinding") {
            return Err(Failure::new(
                IDENTITY,
                "Existing remote publications require their complete original binding.",
            ));
        }
        Ok(())
    }

    async fn reserve_identity(
        &self,
        tx: &impl Transaction,
        plan: &mut Plan,
        kind: Preparation<'_>,
    ) -> Result<(), Failure> {
        let scope = self.scope;
        let id = key(
            "publication-identity",
            &json!([scope.instance, scope.publication]),
        )?;
        let hash = fingerprint(&json!([self.identity(), scope.publication]))?;
        if let Some(claim) = tx.claim(&id).await? {
            if matches!(kind, Preparation::Adapt(_))
                || !self.owns(&claim, &id, "identity")
                || claim["fingerprint"] != hash
            {
                return Err(Failure::new(
                    IDENTITY,
                    "The Publication identity is already reserved.",
                ));
            }
        } else {
            plan.claims.push(self.claim(&id, "identity", &hash));
        }

        Ok(())
    }
}
