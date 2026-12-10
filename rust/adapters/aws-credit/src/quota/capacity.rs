use super::*;
use std::collections::HashSet;
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    pub(super) async fn query(
        &self,
        table: &str,
        pk: &str,
        prefix: Option<&str>,
    ) -> Result<Vec<Value>> {
        self.query_with_cursor_error(table, pk, prefix, "Billing query cursor repeated")
            .await
    }
    pub(super) async fn query_with_cursor_error(
        &self,
        table: &str,
        pk: &str,
        prefix: Option<&str>,
        cursor_error: &str,
    ) -> Result<Vec<Value>> {
        let mut cursor = None;
        let mut cursors = HashSet::new();
        let mut rows = Vec::new();
        loop {
            let mut values = json!({":pk":pk});
            if let Some(prefix) = prefix {
                values[":prefix"] = json!(prefix);
            }
            let r = self
                .client
                .query()
                .table_name(table)
                .key_condition_expression(if prefix.is_some() {
                    "PK = :pk AND begins_with(SK, :prefix)"
                } else {
                    "PK = :pk"
                })
                .set_expression_attribute_values(Some(document::item(&values)?))
                .consistent_read(true)
                .set_exclusive_start_key(cursor)
                .send()
                .await
                .map_err(|e| Error::invalid(e.to_string()))?;
            for item in r.items.unwrap_or_default() {
                rows.push(document::document(item)?);
            }
            cursor = r.last_evaluated_key;
            if let Some(key) = &cursor {
                if !cursors.insert(hash(&document::document(key.clone())?)) {
                    return Err(Error::invalid(cursor_error));
                }
            } else {
                break;
            }
        }
        Ok(rows)
    }
    pub(super) async fn usage_events(&self, scope: &Value) -> Result<Vec<Value>> {
        let pk = scope_key(scope)?;
        let rows = self.query(&self.credits_table, &pk, Some("EVENT#")).await?;
        let mut seen = HashSet::new();
        let mut events = Vec::new();
        for row in rows {
            if row["entityType"] != "BILLING_USAGE_EVENT"
                || row["PK"] != pk
                || row["eventId"]
                    .as_str()
                    .is_none_or(|id| row["SK"] != format!("EVENT#{id}"))
                || !seen.insert(row["SK"].clone())
            {
                return Err(Error::invalid("Billing query returned an invalid record"));
            }
            if scope_key(&row)? != pk {
                return Err(Error::invalid("Billing persistence scope mismatch"));
            }
            let event = super::super::clean(&row)?;
            self.credits.ledger().policy.validate_event(&event)?;
            events.push(event);
        }
        events.sort_by(|a, b| {
            self.resolver.compare(
                a["observedAt"].as_str().unwrap(),
                b["observedAt"].as_str().unwrap(),
            )
        });
        Ok(events)
    }
    pub async fn initialize_capacity(&self, creator: &str, input: &Value) -> Result<()> {
        let p = self.policy(creator, input.get("periodAt")).await?;
        let kind = input["kind"]
            .as_str()
            .filter(|s| ["storage", "delivery"].contains(s))
            .ok_or_else(|| Error::invalid("An authoritative capacity baseline is required"))?;
        if !identifier(&input["proofId"]) {
            return Err(Error::invalid(
                "An authoritative capacity baseline is required",
            ));
        }
        required(&input["usedBytes"], false)?;
        let scope = &p["scope"];
        let period = if kind == "storage" {
            Value::Null
        } else {
            p["deliveryPeriod"].clone()
        };
        let baseline = hash(
            &json!({"kind":kind,"usedBytes":input["usedBytes"],"proofId":input["proofId"],"scope":scope,"creatorId":creator,"period":period}),
        );
        if truthy_field(&p, "capacityBaselineHashes").is_some_and(|b| b[kind] != baseline) {
            return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
        }
        let prove = |saved: Option<&Value>| -> Result<()> {
            if saved.is_none_or(|c| c["baselineHash"] != baseline) {
                return Err(Error::invalid("Capacity baseline conflicts"));
            }
            Ok(())
        };
        let existing = self
            .counter(creator, scope, kind, &p["deliveryPeriod"])
            .await?;
        if existing.is_some() {
            return prove(existing.as_ref());
        }
        if p["initializationAllowed"] == false {
            return Err(Error::invalid("CAPACITY_INITIALIZATION_HELD"));
        }
        let c = self.control(creator).await?;
        if pinned(c.as_ref()) {
            return Err(Error::invalid("QUOTA_CREATOR_REMOVAL_PINNED"));
        }
        let events = self.usage_events(scope).await?;
        let measured = events
            .iter()
            .filter(|e| {
                if kind == "storage" {
                    matches!(
                        e["category"].as_str(),
                        Some("STORAGE_BYTES_OBSERVED" | "STORAGE_BYTES_ADJUSTMENT")
                    )
                } else {
                    e["category"] == "DELIVERY_BYTES_OBSERVED"
                        && contains(&p["deliveryPeriod"], &e["observedAt"])
                }
            })
            .collect::<Vec<_>>();
        let total = measured
            .iter()
            .fold(0., |n, e| n + e["quantity"].as_f64().unwrap());
        if measured.iter().any(|e| {
            e["category"] != "STORAGE_BYTES_ADJUSTMENT" && e["quantity"].as_f64().unwrap() < 0.
        }) || required(&json!(total), false)? != required(&input["usedBytes"], false)?
        {
            return Err(Error::invalid(
                "Capacity baseline differs from the financial byte ledger",
            ));
        }
        let sk = if kind == "storage" {
            "STORAGE".into()
        } else {
            format!("DELIVERY#{}", p["deliveryPeriod"]["key"].as_str().unwrap())
        };
        let pk = self.pk(creator, scope);
        let counter = json!({"PK":pk,"SK":sk,"entityType":"MANAGED_USAGE_CAPACITY","schemaVersion":2,"creatorId":creator,"scope":scope,"kind":kind,"period":period,"usedBytes":input["usedBytes"],"reservedBytes":0,"baselineHash":baseline,"version":1});
        let marker = json!({"PK":pk,"SK":format!("BASELINE#{sk}"),"entityType":"MANAGED_USAGE_BASELINE","schemaVersion":2,"version":1,"baselineHash":baseline});
        let mut writes = vec![
            self.put(counter, None),
            self.put(marker, None),
            self.control_write(creator, c.as_ref())?,
        ];
        writes.extend(self.guards(&p["guards"])?);
        match self.execute(writes).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let saved = self
                    .counter(creator, scope, kind, &p["deliveryPeriod"])
                    .await?;
                if saved.is_none() {
                    return Err(e);
                }
                prove(saved.as_ref())
            }
        }
    }
    pub async fn inspect_capacity(
        &self,
        creator: &str,
        scope: &Value,
        period: &Value,
    ) -> Result<Value> {
        scope_key(scope)?;
        if !id(creator)
            || scope["dataHomeRegion"] != self.region
            || !valid_period(period)
            || self.region().is_err()
        {
            return Err(Error::invalid(
                "Explicit regional capacity observation is required",
            ));
        }
        let (storage, delivery) = tokio::try_join!(
            self.counter(creator, scope, "storage", period),
            self.counter(creator, scope, "delivery", period)
        )?;
        let storage = storage.ok_or_else(|| Error::invalid("CAPACITY_BASELINE_REQUIRED"))?;
        let mut guards = Vec::new();
        for (kind, counter) in [("storage", Some(&storage)), ("delivery", delivery.as_ref())] {
            let pk = self.pk(creator, scope);
            let sk = if kind == "storage" {
                "STORAGE".into()
            } else {
                format!("DELIVERY#{}", period["key"].as_str().unwrap())
            };
            let Some(counter) = counter else {
                for key in [&sk, &format!("BASELINE#{sk}")] {
                    guards.push(json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":pk,"SK":key},"ConditionExpression":"attribute_not_exists(PK)"}}));
                }
                continue;
            };
            guards.push(json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":counter["PK"],"SK":counter["SK"]},"ConditionExpression":"#type = :type AND #schema = :schema AND #creator = :creator AND #scope = :scope AND #kind = :kind AND #period = :period AND #hash = :hash AND #version = :version AND #used = :used AND #reserved = :reserved","ExpressionAttributeNames":{"#type":"entityType","#schema":"schemaVersion","#creator":"creatorId","#scope":"scope","#kind":"kind","#period":"period","#hash":"baselineHash","#version":"version","#used":"usedBytes","#reserved":"reservedBytes"},"ExpressionAttributeValues":{":type":counter["entityType"],":schema":counter["schemaVersion"],":creator":counter["creatorId"],":scope":counter["scope"],":kind":counter["kind"],":period":counter["period"],":hash":counter["baselineHash"],":version":counter["version"],":used":counter["usedBytes"],":reserved":counter["reservedBytes"]}}}));
            let marker = self
                .get(
                    counter["PK"].as_str().unwrap(),
                    &format!("BASELINE#{}", counter["SK"].as_str().unwrap()),
                )
                .await?
                .filter(|m| {
                    m["baselineHash"] == counter["baselineHash"]
                        && m["entityType"] == "MANAGED_USAGE_BASELINE"
                        && m["version"] == 1
                        && m["schemaVersion"] == 2
                })
                .ok_or_else(|| Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"))?;
            guards.push(json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":marker["PK"],"SK":marker["SK"]},"ConditionExpression":"#type = :type AND #schema = :schema AND #version = :version AND #hash = :hash","ExpressionAttributeNames":{"#type":"entityType","#schema":"schemaVersion","#version":"version","#hash":"baselineHash"},"ExpressionAttributeValues":{":type":marker["entityType"],":schema":marker["schemaVersion"],":version":marker["version"],":hash":marker["baselineHash"]}}}));
        }
        Ok(
            json!({"scope":scope,"deliveryPeriod":period,"storage":storage,"delivery":delivery,"guards":guards}),
        )
    }
    pub async fn capacity_initialization_evidence(
        &self,
        creator: &str,
        period_at: Option<&Value>,
    ) -> Result<Value> {
        let p = self.policy(creator, period_at).await?;
        let snapshot = self
            .inspect_capacity(creator, &p["scope"], &p["deliveryPeriod"])
            .await?;
        if snapshot["delivery"].is_null() {
            return Err(Error::invalid("CAPACITY_BASELINE_REQUIRED"));
        }
        if truthy_field(&p, "capacityBaselineHashes").is_some_and(|b| {
            snapshot["storage"]["baselineHash"] != b["storage"]
                || snapshot["delivery"]["baselineHash"] != b["delivery"]
        }) {
            return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
        }
        Ok(
            json!({"scope":p["scope"],"deliveryPeriod":p["deliveryPeriod"],"storageBaselineHash":snapshot["storage"]["baselineHash"],"deliveryBaselineHash":snapshot["delivery"]["baselineHash"],"guards":snapshot["guards"]}),
        )
    }
    pub async fn balance(&self, creator: &str) -> Result<Value> {
        let p = self.policy(creator, None).await?;
        let (storage, delivery) = self
            .counters(
                creator,
                &p["scope"],
                &p["deliveryPeriod"],
                truthy_field(&p, "capacityBaselineHashes"),
            )
            .await?;
        let (used, reserved, _) = self.delivery_budget(creator, &p, &delivery).await?;
        let lots = self.credits.ledger().lots(&p["scope"]).await?;
        let now = self.now()?;
        let (mut available, mut held, mut expired) = (0i128, 0i128, 0i128);
        let mut earliest: Option<Value> = None;
        for lot in lots {
            held += count(&lot, "reservedQuantity")?;
            if lot["grantedAt"].as_str() > now.as_str()
                || lot.get("status").is_some_and(|v| *v != "AVAILABLE")
            {
                continue;
            }
            let free = count(&lot, "remainingQuantity")? - count(&lot, "reservedQuantity")?;
            if lot["expiresAt"].as_str() <= now.as_str() {
                expired += free;
            } else {
                available += free;
                if free > 0
                    && earliest
                        .as_ref()
                        .is_none_or(|e| lot["expiresAt"].as_str() < e.as_str())
                {
                    earliest = Some(lot["expiresAt"].clone());
                }
            }
        }
        if [available, held, expired]
            .iter()
            .any(|n| !(0..=MAX).contains(n))
        {
            return Err(Error::invalid("Credit balance exceeds safe integer range"));
        }
        let mut result = json!({"availableProcessingCredits":sum(available)?,"reservedProcessingCredits":sum(held)?,"expiredUnspentCredits":sum(expired)?,"storageUsedBytes":storage["usedBytes"],"storageReservedBytes":storage["reservedBytes"],"deliveryUsedBytes":used,"deliveryReservedBytes":reserved,"storageLimitBytes":p["storageLimitBytes"],"deliveryLimitBytes":p["deliveryLimitBytes"],"deliveryPeriodKey":p["deliveryPeriod"]["key"],"deliveryPeriodStart":p["deliveryPeriod"]["start"],"deliveryPeriodEnd":p["deliveryPeriod"]["end"]});
        if let Some(e) = earliest {
            result["earliestExpiry"] = e;
        }
        Ok(result)
    }
}
