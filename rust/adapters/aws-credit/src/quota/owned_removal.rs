use super::*;
fn fingerprint(v: &Value) -> String {
    hash(
        &json!({"creatorId":v["creatorId"],"operation":v["operation"],"originalIdempotencyKey":v["originalIdempotencyKey"],"storageBytesRemoved":v["storageBytesRemoved"],"proofId":v["proofId"],"observedAt":v["observedAt"]}),
    )
}
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    fn removal_key(&self, key: &str) -> String {
        format!("STORAGE-REMOVAL#{}", hash(&json!(key)))
    }
    fn require_owned_removal_receipt(&self, input: &Value, r: Option<&Value>) -> Result<()> {
        let Some(r) = r.filter(|r| {
            r["state"] == "SETTLED"
                && r["creatorId"] == input["creatorId"]
                && r["operation"] == input["operation"]
                && r["key"] == input["originalIdempotencyKey"]
                && r["amounts"]["credits"] == 0
                && r["amounts"]["delivery"] == 0
                && r["amounts"]["storage"] == input["storageBytesRemoved"]
                && r["settlement"].is_object()
                && r["settlement"]["amounts"]["credits"] == 0
                && r["settlement"]["amounts"]["delivery"] == 0
                && r["settlement"]["amounts"]["storage"] == input["storageBytesRemoved"]
                && r["settlement"]["observedAt"].as_str() <= input["observedAt"].as_str()
        }) else {
            return Err(Error::invalid(
                "The exact full original SETTLED storage-only receipt is required",
            ));
        };
        if input
            .get("originalSettlementHash")
            .is_some_and(|h| *h != r["settlement"]["hash"])
        {
            return Err(Error::invalid(
                "The original settled storage fingerprint changed",
            ));
        }
        Ok(())
    }
    fn owned_removal_event(&self, input: &Value, scope: &Value, original: &Value) -> Result<Value> {
        let id = format!(
            "quota-storage-removal:{}",
            hash(&json!([
                self.instance,
                input["creatorId"],
                scope,
                input["originalIdempotencyKey"]
            ]))
        );
        let linked = original["settlement"]["events"]
            .as_array()
            .and_then(|a| a.iter().find(|e| e["category"] == "STORAGE_BYTES_OBSERVED"))
            .ok_or_else(|| Error::invalid("The actual original positive byte event is required"))?;
        Ok(set(
            scope.clone(),
            json!({"eventId":id,"idempotencyKey":id,"category":"STORAGE_BYTES_ADJUSTMENT","quantity":-required(&input["storageBytesRemoved"],false)?,"baseUnit":"BYTE","observedAt":input["observedAt"],"periodKey":input["observedAt"].as_str().and_then(|s|s.get(..7)),"sourceSystem":"managed-usage-quota-owned-removal","referenceId":original["creditReservationId"],"linkedEventId":linked["eventId"]}),
        ))
    }
    pub(super) async fn owned_removal(
        &self,
        creator: &str,
        scope: &Value,
        key: &str,
    ) -> Result<Option<Value>> {
        let Some(v) = self
            .get(&self.pk(creator, scope), &self.removal_key(key))
            .await?
        else {
            return Ok(None);
        };
        if v["PK"] != self.pk(creator, scope)
            || v["SK"] != self.removal_key(key)
            || v["entityType"] != "MANAGED_OWNED_STORAGE_REMOVAL"
            || v["schemaVersion"] != 1
            || v["version"] != 1
            || v["creatorId"] != creator
            || v["originalIdempotencyKey"] != key
            || !hex(&v["originalSettlementHash"])
            || !same(&v["scope"], scope)
            || !identifier(&v["operation"])
            || !identifier(&v["proofId"])
            || required(&v["storageBytesRemoved"], false).is_err()
            || required(&v["storageBytesRemoved"], false)? < 1
            || !instant(&v["observedAt"])
            || !instant(&v["recordedAt"])
            || v["observedAt"].as_str() > v["recordedAt"].as_str()
        {
            return Err(Error::invalid(
                "The exact original immutable storage-removal record requires reconciliation",
            ));
        }
        let original = self.receipt(creator, scope, key).await?;
        self.require_owned_removal_receipt(&v, original.as_ref())?;
        let event = self.owned_removal_event(&v, scope, original.as_ref().unwrap())?;
        if !same(&v["event"], &event) || !self.credits.ledger().verify_usage(scope, &event).await? {
            return Err(Error::invalid(
                "The original negative byte event requires reconciliation",
            ));
        }
        Ok(Some(v))
    }
    pub async fn record_owned_storage_removal(&self, input: &Value) -> Result<()> {
        if !identifier(&input["creatorId"])
            || !identifier(&input["operation"])
            || !identifier(&input["originalIdempotencyKey"])
            || !identifier(&input["proofId"])
            || !instant(&input["observedAt"])
            || required(&input["storageBytesRemoved"], false).is_err()
            || required(&input["storageBytesRemoved"], false)? < 1
        {
            return Err(Error::invalid(
                "The exact actual owned-storage absence fact is required",
            ));
        }
        let creator = input["creatorId"].as_str().unwrap();
        let key = input["originalIdempotencyKey"].as_str().unwrap();
        let prove = |v: &Value| -> Result<()> {
            if fingerprint(v) != fingerprint(input) {
                return Err(Error::invalid("Owned-storage removal idempotency conflict"));
            }
            Ok(())
        };
        let archived = self.control(creator).await?;
        if let Some(c) = &archived
            && c["state"] == "FINALIZED"
            && let Some(scope) = c.get("financialScope")
        {
            let previous=self.owned_removal(creator,scope,key).await?.ok_or_else(||Error::invalid("A finalized Creator accepts only its exact existing terminal storage removal"))?;
            return prove(&previous);
        }
        for attempt in 0..5 {
            let p = self.policy(creator, None).await?;
            let scope = &p["scope"];
            if let Some(prior) = self.owned_removal(creator, scope, key).await? {
                return prove(&prior);
            }
            let original = self.receipt(creator, scope, key).await?;
            self.require_owned_removal_receipt(input, original.as_ref())?;
            let original = original.unwrap();
            let control = self.control(creator).await?;
            if control.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
                return Err(Error::invalid(
                    "A finalized Creator cannot acquire a new storage-removal fact",
                ));
            }
            let counter = self
                .counter(creator, scope, "storage", &original["period"])
                .await?;
            let at = self.now()?;
            if counter.as_ref().is_none_or(|c| {
                c["usedBytes"].as_f64() < input["storageBytesRemoved"].as_f64()
                    || truthy_field(&p, "capacityBaselineHashes")
                        .is_some_and(|b| c["baselineHash"] != b["storage"])
            }) || input["observedAt"].as_str() > at.as_str()
            {
                if let Some(committed) = self.owned_removal(creator, scope, key).await? {
                    return prove(&committed);
                }
                return Err(Error::invalid(
                    "The actual original stored-byte counter requires reconciliation",
                ));
            }
            let counter = counter.unwrap();
            let event = self.owned_removal_event(input, scope, &original)?;
            let value = set(
                input.clone(),
                json!({"PK":self.pk(creator,scope),"SK":self.removal_key(key),"entityType":"MANAGED_OWNED_STORAGE_REMOVAL","schemaVersion":1,"scope":scope,"version":1,"originalSettlementHash":original["settlement"]["hash"],"recordedAt":at,"event":event}),
            );
            let original_guard = json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":original["PK"],"SK":original["SK"]},"ConditionExpression":"#version = :version AND #settlement = :settlement","ExpressionAttributeNames":{"#version":"version","#settlement":"settlement"},"ExpressionAttributeValues":{":version":original["version"],":settlement":original["settlement"]}}});
            let mut writes=vec![self.control_write(creator,control.as_ref())?,self.put(value,None),self.put(set(counter.clone(),json!({"usedBytes":sum(count(&counter,"usedBytes")?-required(&input["storageBytesRemoved"],false)?)?,"version":sum(count(&counter,"version")?+1)?})),Some(&counter)),original_guard];
            writes.extend(self.ownership_guards(&p)?);
            writes.extend(self.credits.ledger().prepare_usage(scope, &event)?);
            match self.execute(writes).await {
                Ok(()) => {
                    let current =
                        self.owned_removal(creator, scope, key)
                            .await?
                            .ok_or_else(|| {
                                Error::invalid("The actual owned removal receipt was not retained")
                            })?;
                    return prove(&current);
                }
                Err(e) => {
                    if let Some(current) = self.owned_removal(creator, scope, key).await? {
                        return prove(&current);
                    }
                    if !retry(&e) || attempt == 4 {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }
}
