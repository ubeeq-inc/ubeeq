use super::*;
use aws_sdk_dynamodb::types::{ConditionCheck, TransactWriteItem};

/// Evidence returned only after checking the exact conditions in DynamoDB.
/// Bind the conditions to the accepting transaction on this same regional
/// client. A decision alone cannot guard a later write. Captures are neither
/// credentials nor reusable leases. Reopen authority on conflict or expiry.
#[must_use]
pub struct CheckedAdmission {
    decision: Value,
    conditions: Option<Vec<ConditionCheck>>,
}

impl CheckedAdmission {
    fn denied(reason: impl AsRef<str>) -> Self {
        Self {
            decision: denied(reason),
            conditions: None,
        }
    }

    /// Same response as the corresponding check_current_* method.
    pub fn decision(&self) -> &Value {
        &self.decision
    }

    /// All checked revision conditions, or None on denial. Never treat a
    /// denial as an empty list of requirements on a permitted operation.
    pub fn into_conditions(self) -> Option<Vec<ConditionCheck>> {
        self.conditions
    }
}

impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    /// Captures the old admission revision BEFORE resolving current policy.
    /// The downstream writer must keep every returned condition in its final
    /// financial transaction, in addition to its own payment/owner authority.
    pub async fn financial_routing(&self, creator: &str) -> Result<Value> {
        self.require_financial_ledger(&self.financial_binding())?;
        let issue = self.capture_financial_issue(creator).await?;
        if issue["allowed"] != true {
            return Err(Error::invalid("CREATOR_FINANCIAL_REMOVAL_PINNED"));
        }
        let p = self.policy(creator, None).await?;
        let mut guards = self.guards(&p["guards"])?;
        guards.extend(issue["guards"].as_array().unwrap().clone());
        Ok(json!({"scope":p["scope"],"guards":guards}))
    }
    pub async fn capture_financial_issue(&self, creator: &str) -> Result<Value> {
        if !id(creator) || self.region().is_err() {
            return Err(Error::invalid(
                "The actual configured financial Creator/data-home is required",
            ));
        }
        let c = self.control(creator).await?;
        Ok(
            json!({"allowed":!pinned(c.as_ref()),"snapshot":c,"guards":[self.control_condition(creator,c.as_ref())]}),
        )
    }
    pub async fn financial_issue_fence(&self, creator: &str) -> Result<Vec<Value>> {
        let actual = self.capture_financial_issue(creator).await?;
        if actual["allowed"] != true {
            return Err(Error::invalid("CREATOR_FINANCIAL_REMOVAL_PINNED"));
        }
        Ok(actual["guards"].as_array().unwrap().clone())
    }
    pub async fn read_current_capacity(&self, creator: &str) -> Result<Value> {
        if !id(creator) {
            return Err(Error::invalid("An actual Creator is required"));
        }
        for attempt in 0..5 {
            let c = self.control(creator).await?;
            if pinned(c.as_ref()) {
                return Err(Error::invalid("QUOTA_CREATOR_REMOVAL_PINNED"));
            }
            let p = self.policy(creator, None).await?;
            if p["admissionAllowed"] != true || !contains(&p["deliveryPeriod"], &self.now()?) {
                return Err(Error::invalid(
                    p["reasonCode"].as_str().unwrap_or("QUOTA_ADMISSION_DENIED"),
                ));
            }
            let mut writes = vec![self.control_condition(creator, c.as_ref())];
            writes.extend(self.guards(&p["guards"])?);
            match self.execute(writes).await {
                Ok(()) => {
                    return Ok(
                        json!({"storageLimitBytes":p["storageLimitBytes"],"deliveryLimitBytes":p["deliveryLimitBytes"]}),
                    );
                }
                Err(e) if !retry(&e) || attempt == 4 => return Err(e),
                Err(_) => {}
            }
        }
        Err(Error::invalid("QUOTA_ADMISSION_CHANGED"))
    }

    async fn check_conditions(
        &self,
        input: Vec<Value>,
        decision: Value,
    ) -> Result<CheckedAdmission> {
        if input.is_empty() || decision["allowed"] != true {
            return Err(Error::invalid("Missing current quota conditions"));
        }
        let conditions = input
            .iter()
            .map(|value| {
                document::transaction(value)?
                    .condition_check
                    .ok_or_else(|| Error::invalid("Expected only quota conditions"))
            })
            .collect::<Result<Vec<_>>>()?;
        let items = conditions
            .iter()
            .cloned()
            .map(|check| TransactWriteItem::builder().condition_check(check).build())
            .collect();
        self.submit(items).await?;
        Ok(CheckedAdmission {
            decision,
            conditions: Some(conditions),
        })
    }
    pub async fn check_current_policy(&self, input: &Value) -> Result<Value> {
        Ok(self.capture_current_policy(input).await?.decision)
    }

    /// Check current policy and retain the exact successful attempt's
    /// conditions for a subsequent atomic write. Keep all unrelated host
    /// authorization, time limits and ownership checks in force.
    pub async fn capture_current_policy(&self, input: &Value) -> Result<CheckedAdmission> {
        if !identifier(&input["creatorId"]) || !identifier(&input["operation"]) {
            return Err(Error::invalid(
                "An actual Creator and policy operation are required",
            ));
        }
        let creator = input["creatorId"].as_str().unwrap();
        for _ in 0..5 {
            let c = self.control(creator).await?;
            if pinned(c.as_ref()) {
                return Ok(CheckedAdmission::denied("QUOTA_CREATOR_REMOVAL_PINNED"));
            }
            let p = self.policy(creator, None).await?;
            if p["admissionAllowed"] != true || !contains(&p["deliveryPeriod"], &self.now()?) {
                return Ok(CheckedAdmission::denied(
                    p["reasonCode"].as_str().unwrap_or("QUOTA_ADMISSION_DENIED"),
                ));
            }
            let mut writes = vec![self.control_condition(creator, c.as_ref())];
            writes.extend(self.guards(&p["guards"])?);
            match self.check_conditions(writes, json!({"allowed":true})).await {
                Ok(checked) => return Ok(checked),
                Err(e) if !retry(&e) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(CheckedAdmission::denied("QUOTA_ADMISSION_CHANGED"))
    }
    pub async fn check_current_admission(&self, input: &Value) -> Result<Value> {
        Ok(self.capture_current_admission(input).await?.decision)
    }

    /// Check current admission and retain the exact successful attempt's
    /// conditions for a subsequent atomic write. Keep all unrelated host
    /// authorization, time limits and ownership checks in force.
    pub async fn capture_current_admission(&self, input: &Value) -> Result<CheckedAdmission> {
        if !identifier(&input["idempotencyKey"]) || !identifier(&input["operation"]) {
            return Err(Error::invalid("A stable execution identity is required"));
        }
        let creator = input["creatorId"].as_str().unwrap_or("");
        let key = input["idempotencyKey"].as_str().unwrap();
        for _ in 0..5 {
            let c = self.control(creator).await?;
            if pinned(c.as_ref()) {
                return Ok(CheckedAdmission::denied("QUOTA_CREATOR_REMOVAL_PINNED"));
            }
            let p = self.policy(creator, None).await?;
            if p["admissionAllowed"] != true || !contains(&p["deliveryPeriod"], &self.now()?) {
                return Ok(CheckedAdmission::denied(
                    p["reasonCode"].as_str().unwrap_or("QUOTA_ADMISSION_DENIED"),
                ));
            }
            let scope = &p["scope"];
            let r = self.receipt(creator, scope, key).await?;
            let Some(r) =
                r.filter(|r| r["operation"] == input["operation"] && r["state"] == "RESERVED")
            else {
                return Ok(CheckedAdmission::denied("QUOTA_RESERVATION_UNAVAILABLE"));
            };
            let expected = truthy_field(&p, "capacityBaselineHashes").map(|b| {
                let mut e = json!({"storage":b["storage"]});
                if same(&r["period"], &p["deliveryPeriod"]) {
                    e["delivery"] = b["delivery"].clone();
                }
                e
            });
            let (storage, delivery) = self
                .counters(creator, scope, &r["period"], expected.as_ref())
                .await?;
            if count(&storage, "reservedBytes")? < count(&r["amounts"], "storage")?
                || count(&delivery, "reservedBytes")? < count(&r["amounts"], "delivery")?
            {
                return Err(Error::invalid(
                    "Managed capacity reservation evidence conflicts",
                ));
            }
            let delivery_amount = count(&r["amounts"], "delivery")?;
            if delivery_amount > 0
                && !same(&r["period"], &p["deliveryPeriod"])
                && !same(&r["period"], &p["deliveryBudget"]["priorPeriod"])
            {
                return Ok(CheckedAdmission::denied(
                    "DELIVERY_RESERVATION_PERIOD_ENDED",
                ));
            }
            if count(&r["amounts"], "storage")? > 0
                && count(&storage, "usedBytes")? + count(&storage, "reservedBytes")?
                    > count(&p, "storageLimitBytes")?
            {
                return Ok(CheckedAdmission::denied("STORAGE_QUOTA_EXCEEDED"));
            }
            let active =
                if !truthy(&p["deliveryBudget"]) || same(&r["period"], &p["deliveryPeriod"]) {
                    delivery.clone()
                } else {
                    self.counter(creator, scope, "delivery", &p["deliveryPeriod"])
                        .await?
                        .ok_or_else(|| Error::invalid("CAPACITY_BASELINE_REQUIRED"))?
                };
            if truthy_field(&p, "capacityBaselineHashes").is_some_and(|b| {
                (truthy(&p["deliveryBudget"]) || same(&r["period"], &p["deliveryPeriod"]))
                    && active["baselineHash"] != b["delivery"]
            }) {
                return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
            }
            let (used, reserved, prior) = self.delivery_budget(creator, &p, &active).await?;
            if delivery_amount > 0 && used + reserved > count(&p, "deliveryLimitBytes")? {
                return Ok(CheckedAdmission::denied("DELIVERY_QUOTA_EXCEEDED"));
            }
            let mut conditions = vec![self.control_condition(creator, c.as_ref())];
            for v in [&r, &storage, &delivery] {
                conditions.push(json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":v["PK"],"SK":v["SK"]},"ConditionExpression":"#version = :version","ExpressionAttributeNames":{"#version":"version"},"ExpressionAttributeValues":{":version":v["version"]}}}));
            }
            if delivery_amount > 0
                && let Some(prior) = &prior
            {
                let other = if same(&delivery["period"], &p["deliveryPeriod"]) {
                    prior
                } else {
                    &active
                };
                conditions.push(self.counter_revision(other));
            }
            if count(&r["amounts"], "credits")? > 0 {
                let f = self
                    .credits
                    .get(scope, r["creditReservationId"].as_str().unwrap())
                    .await?;
                let lots = self.credits.ledger().lots(scope).await?;
                let now = self.now()?;
                let Some(f) = f.filter(|f| f["state"] == "RESERVED") else {
                    return Ok(CheckedAdmission::denied("QUOTA_RESERVATION_UNAVAILABLE"));
                };
                for a in f["allocations"].as_array().unwrap() {
                    let lot = lots.iter().find(|l| l["lotId"] == a["lotId"]);
                    let Some(l) = lot.filter(|l| {
                        l.get("status").is_none_or(|v| *v == "AVAILABLE")
                            && l["expiresAt"].as_str() > now.as_str()
                            && l["grantedAt"].as_str() <= now.as_str()
                            && l["reservedQuantity"].as_f64() >= a["quantity"].as_f64()
                    }) else {
                        return Ok(CheckedAdmission::denied("PROCESSING_CREDITS_UNAVAILABLE"));
                    };
                    conditions.push(json!({"ConditionCheck":{"TableName":self.credits_table,"Key":{"PK":scope_key(scope)?,"SK":format!("LOT#{}",l["lotId"].as_str().unwrap())},"ConditionExpression":"#version = :version","ExpressionAttributeNames":{"#version":"version"},"ExpressionAttributeValues":{":version":l["version"]}}}));
                }
            }
            conditions.extend(self.guards(&p["guards"])?);
            match self.check_conditions(conditions, allowed(key)).await {
                Ok(checked) => return Ok(checked),
                Err(e) if !retry(&e) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(CheckedAdmission::denied("QUOTA_ADMISSION_CHANGED"))
    }
}
