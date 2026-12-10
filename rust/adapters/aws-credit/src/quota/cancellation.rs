use super::evidence::removal_identity;
use super::removal::{original_scope, removal_key};
use super::*;
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    pub(super) fn removal_input(&self, input: &Value) -> Result<(Value, String)> {
        if !removal_identity(input)
            || input["token"]
                .as_str()
                .is_none_or(|s| s.encode_utf16().count() < 16 || js_trim(s) != s)
            || input["home"]["instanceId"] != self.instance
            || input["home"]["region"] != self.region
        {
            return Err(Error::invalid(
                "The actual configured Creator birth/home and server-owned removal operation token are required",
            ));
        }
        let identity = json!({"creatorId":input["creatorId"],"creatorCreatedAt":input["creatorCreatedAt"],"creatorBirthFingerprint":input["creatorBirthFingerprint"],"ownerUserId":input["ownerUserId"],"home":input["home"],"operationId":input["operationId"]});
        Ok((identity, hash(&input["token"])))
    }
    fn cancellation_sk(&self, identity: &Value) -> String {
        format!(
            "REMOVAL_CANCEL#{}",
            hash(&json!([
                identity["creatorCreatedAt"],
                identity["creatorBirthFingerprint"],
                identity["operationId"]
            ]))
        )
    }
    fn validate_cancellation(&self, v: Value, creator: &str) -> Result<Value> {
        if !v.is_object()
            || v["PK"] != self.control_pk(creator)
            || !v["SK"].is_string()
            || v["version"] != 1
            || v["entityType"] != "MANAGED_CREATOR_REMOVAL_CANCELLED"
            || v["schemaVersion"] != 1
            || !removal_identity(&v["identity"])
            || v["identity"]["creatorId"] != creator
            || v["identity"]["home"]["instanceId"] != self.instance
            || v["identity"]["home"]["region"] != self.region
            || v["SK"] != self.cancellation_sk(&v["identity"])
            || !hex(&v["tokenHash"])
            || !original_scope(&v["financialScope"])
            || !instant(&v["cancelledAt"])
            || !v
                .get("priorControlFingerprint")
                .is_some_and(|p| p.is_null() || hex(p))
            || !v["fingerprint"].is_string()
        {
            return Err(Error::invalid(
                "The complete immutable original removal cancellation requires reconciliation",
            ));
        }
        scope_key(&v["financialScope"])?;
        if v["financialScope"]["dataHomeRegion"] != self.region {
            return Err(Error::invalid(
                "The original cancellation financial data home differs",
            ));
        }
        let mut body = v.clone();
        body.as_object_mut().unwrap().remove("fingerprint");
        if v["fingerprint"] != hash(&body) {
            return Err(Error::invalid(
                "The immutable original Creator removal cancellation changed",
            ));
        }
        Ok(v)
    }
    pub(super) async fn removal_cancellation(
        &self,
        identity: &Value,
        token_hash: &str,
    ) -> Result<Option<Value>> {
        let creator = identity["creatorId"].as_str().unwrap();
        let Some(raw) = self
            .get(&self.control_pk(creator), &self.cancellation_sk(identity))
            .await?
        else {
            return Ok(None);
        };
        let v = self.validate_cancellation(raw, creator)?;
        if removal_key(&v["identity"]) != removal_key(identity) || v["tokenHash"] != token_hash {
            return Err(Error::invalid(
                "The original canceled Creator removal birth/home/token differs",
            ));
        }
        Ok(Some(v))
    }
    pub(super) fn legacy_removal_released(
        &self,
        control: Option<&Value>,
        identity: &Value,
        token_hash: &str,
    ) -> Result<bool> {
        let Some(control) = control else {
            return Ok(false);
        };
        let creator = identity["creatorId"].as_str().unwrap();
        for candidate in std::iter::once(control).chain(control["history"].as_array().unwrap()) {
            if candidate["state"] != "RELEASED" {
                continue;
            }
            if candidate["PK"] != self.control_pk(creator)
                || candidate["SK"] != "ADMISSION"
                || candidate["schemaVersion"] != 1
                || candidate["entityType"] != "MANAGED_CREATOR_QUOTA_CONTROL"
                || candidate["instanceId"] != self.instance
                || candidate["creatorId"] != creator
                || candidate["dataHomeRegion"] != self.region
                || !removal_identity(&candidate["identity"])
                || !hex(&candidate["tokenHash"])
                || !instant(&candidate["releasedAt"])
                || !original_scope(&candidate["financialScope"])
            {
                return Err(Error::invalid(
                    "The complete original released removal history requires reconciliation",
                ));
            }
            scope_key(&candidate["financialScope"])?;
            let original = &candidate["identity"];
            if [
                "creatorId",
                "creatorCreatedAt",
                "creatorBirthFingerprint",
                "operationId",
            ]
            .iter()
            .any(|k| original[*k] != identity[*k])
            {
                continue;
            }
            if removal_key(original) != removal_key(identity)
                || candidate["tokenHash"] != token_hash
            {
                return Err(Error::invalid(
                    "The original canceled Creator removal birth/home/token differs",
                ));
            }
            return Ok(true);
        }
        Ok(false)
    }
    pub(super) fn cancellation_absent(&self, identity: &Value) -> Value {
        json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":self.control_pk(identity["creatorId"].as_str().unwrap()),"SK":self.cancellation_sk(identity)},"ConditionExpression":"attribute_not_exists(PK)"}})
    }
    pub(super) async fn removal_cancellations(&self, creator: &str) -> Result<Vec<Value>> {
        let records = self
            .financial_rows(&self.usage_table, &self.control_pk(creator))
            .await?;
        let mut rows = Vec::new();
        for row in records {
            if row["SK"] == "ADMISSION" {
                continue;
            }
            if !row["SK"]
                .as_str()
                .is_some_and(|sk| sk.starts_with("REMOVAL_CANCEL#"))
            {
                return Err(Error::invalid(
                    "Unknown actual Creator admission/control history requires reconciliation",
                ));
            }
            rows.push(self.validate_cancellation(row, creator)?);
        }
        Ok(rows)
    }
    /// Same-operation cancellation is durable even if the original pin's reply
    /// was lost, or its accepting write has not yet committed. Never releases
    /// another operation or a finalized fence and never creates balance history.
    pub async fn cancel_creator_removal(&self, input: &Value) -> Result<RemovalCapture> {
        let (identity, token_hash) = self.removal_input(input)?;
        let creator = identity["creatorId"].as_str().unwrap();
        for attempt in 0..5 {
            let control = self.control(creator).await?;
            if control.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
                return Err(Error::invalid(
                    "A finalized Creator financial fence cannot be canceled",
                ));
            }
            if self
                .removal_cancellation(&identity, &token_hash)
                .await?
                .is_some()
            {
                return self.removal_capture(&identity).await;
            }
            if control
                .as_ref()
                .and_then(|c| c.get("identity"))
                .is_some_and(|i| {
                    i["creatorCreatedAt"] != identity["creatorCreatedAt"]
                        || i["creatorBirthFingerprint"] != identity["creatorBirthFingerprint"]
                })
            {
                return Err(Error::invalid(
                    "A different original Creator birth owns this financial history",
                ));
            }
            let same_original = control.as_ref().is_some_and(|c| {
                c.get("identity")
                    .is_some_and(|i| removal_key(i) == removal_key(&identity))
                    && c["tokenHash"] == token_hash
            });
            if pinned(control.as_ref()) && !same_original {
                return Err(Error::invalid(
                    "Another actual removal operation owns this financial fence",
                ));
            }
            let policy = self.policy(creator, None).await?;
            let scope = control
                .as_ref()
                .and_then(|c| c.get("financialScope"))
                .unwrap_or(&policy["scope"]);
            if !same(scope, &policy["scope"]) {
                return Err(Error::invalid(
                    "The original cancellation financial scope changed",
                ));
            }
            let now = self.now()?;
            let mut cancel = json!({"PK":self.control_pk(creator),"SK":self.cancellation_sk(&identity),"version":1,"entityType":"MANAGED_CREATOR_REMOVAL_CANCELLED","schemaVersion":1,"identity":identity,"tokenHash":token_hash,"financialScope":scope,"cancelledAt":now,"priorControlFingerprint":control.as_ref().map(hash)});
            cancel["fingerprint"] = json!(hash(&cancel));
            let next = if same_original {
                let c = control.as_ref().unwrap();
                set(
                    c.clone(),
                    json!({"state":"RELEASED","releasedAt":now,"updatedAt":now,"version":sum(count(c,"version")?+1)?}),
                )
            } else {
                let mut next = control.clone().unwrap_or_else(|| json!({}));
                next = set(
                    next,
                    self.new_removal_control(
                        &identity,
                        &token_hash,
                        scope,
                        control.as_ref(),
                        &now,
                        "RELEASED",
                    )?,
                );
                next["releasedAt"] = now;
                next
            };
            let mut writes = vec![self.put(cancel, None), self.put(next, control.as_ref())];
            writes.extend(self.ownership_guards(&policy)?);
            match self.execute(writes).await {
                Ok(()) => return self.removal_capture(&identity).await,
                Err(e) => {
                    if self
                        .removal_cancellation(&identity, &token_hash)
                        .await?
                        .is_some()
                    {
                        return self.removal_capture(&identity).await;
                    }
                    if !retry(&e) || attempt == 4 {
                        return Err(e);
                    }
                }
            }
        }
        Err(Error::invalid(
            "The actual original removal cancellation changed concurrently",
        ))
    }
}
