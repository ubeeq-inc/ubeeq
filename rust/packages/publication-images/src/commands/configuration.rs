use super::*;

impl Subject<'_> {
    /// Configure only desired image settings. No publication target or worker
    /// operation is created. Even an unchanged selection records the request.
    pub async fn configure(
        &self,
        tx: &impl Transaction,
        request_id: &str,
        expected: Option<&Value>,
        selection: &Value,
    ) -> Result<Plan, Failure> {
        let receipt_id = self.request("configuration", request_id)?;
        let expected = expected.ok_or(Failure::new(
            "invalid_request",
            "An expected configuration revision is required.",
        ))?;
        let expected = safe_integer(expected).ok_or(Error::InvalidRevision)?;
        let selection = validate_selection(selection, &|v| tx.watermark(v))?;
        let hash = fingerprint(&json!([
            self.identity(),
            self.scope.publication,
            expected,
            selection
        ]))?;
        self.authorize(tx, Action::Configure)?;
        if let Some(receipt) = tx.claim(&receipt_id).await? {
            if !self.owns(&receipt, &receipt_id, "configuration") || receipt["fingerprint"] != hash
            {
                return Err(Failure::new(
                    CONFLICT,
                    "This request ID has different image settings.",
                ));
            }
            let applied = safe_integer(&receipt["configurationRevision"])
                .filter(|r| *r == expected || *r == expected + 1)
                .ok_or(Failure::new(
                    RECONCILE,
                    "Image settings receipt needs reconciliation.",
                ))?;
            let mut plan = self.plan(true);
            plan.applied_revision = Some(applied);
            return Ok(plan);
        }
        let p = self.publication;
        let current = configuration_revision(p)?;
        if current != expected {
            return Err(Failure::new(
                REVISION,
                "Image settings changed. Reload this Publication.",
            ));
        }
        if assigned(p, "copy") {
            super::preparation::validate_copy(&p["copy"])?;
        }
        let mut pending = p.clone();
        pending["imageSelection"] = selection.clone();
        pending
            .as_object_mut()
            .expect("checked publication")
            .remove("unresolvedImageContext");
        tx.validate_selection(self, &pending, &selection)?;
        let old = p
            .get("imageSelection")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(inherited_selection);
        let changed = assigned(p, "unresolvedImageContext")
            || crate::canonical_json(&old)? != crate::canonical_json(&selection)?;
        let mut plan = self.plan(false);
        let applied = current + u64::from(changed);
        if applied > MAX_REVISION {
            return Err(Failure::new(
                REVISION,
                "Configuration revision is exhausted.",
            ));
        }
        if changed {
            let mut next = self.next()?;
            next["imageSelection"] = selection;
            next["configurationRevision"] = json!(applied);
            next.as_object_mut()
                .expect("checked publication")
                .remove("unresolvedImageContext");
            plan.update = Some(next);
        }
        let mut receipt = self.claim(&receipt_id, "configuration", &hash);
        receipt["configurationRevision"] = json!(applied);
        plan.claims.push(receipt);
        plan.audit = Some(self.audit(
            "publication.image-configured",
            json!({"receiptId":receipt_id,"configurationRevision":applied}),
        )?);
        plan.applied_revision = Some(applied);
        Ok(plan)
    }
}
