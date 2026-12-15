//! Durable mixed quota accounting. The injected resolver supplies current
//! server-owned authority and protected policy guards, never request assertions.
//! This component does not establish principal/account/Creator/home ownership.
mod admission;
pub use admission::CheckedAdmission;
mod cancellation;
mod capacity;
mod closure;
mod data;
mod evidence;
mod migration;
mod owned_removal;
mod removal;
use super::{AwsLedger, Policy as CreditPolicy, document, read_error, scope_key};
use aws_sdk_dynamodb::{Client, error::ProvideErrorMetadata};
use data::*;
pub use removal::{PreparedRemoval, RemovalCapture, RemovalPin};
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};
use ubeeq_credit_reservations::{
    Error, Ledger, Limits, Reservations, Result, canonical::hash, scope_of,
};
/// Resolve fresh policy and original point-read conditions. A time requests the
/// protected historical delivery period for an actual delayed physical effect.
pub trait Policy {
    /// Preserve the host's locale-aware stable event/inventory ordering.
    fn compare(&self, a: &str, b: &str) -> std::cmp::Ordering;
    /// Host policy for resolving remaining grants during Creator removal.
    /// The adapter supplies a fully validated actual lot and observation time.
    /// Provider/source classes and product-specific resolution rules stay here.
    fn removal_lot_blockers(&self, lot: &Value, now: &str) -> Result<Vec<Value>>;
    fn resolve(
        &self,
        creator: &str,
        observed_at: Option<&str>,
    ) -> impl Future<Output = Result<Value>>;
}
/// Operational addresses, not a proof of account or Creator ownership.
pub struct Configuration {
    pub credits_table: String,
    pub usage_table: String,
    pub instance: String,
    pub region: String,
}
/// An actual borrowed financial ledger from one fixed quota adapter. Its native
/// identity cannot be recreated from client settings or serializable addresses.
/// This binding establishes consistency only; it conveys no spend authority.
pub struct FinancialBinding<'a, C> {
    owner: &'a Arc<()>,
    ledger: &'a AwsLedger<C>,
    credits_table: &'a str,
    instance: &'a str,
    region: &'a str,
}
impl<'a, C> FinancialBinding<'a, C> {
    pub fn ledger(&self) -> &'a AwsLedger<C> {
        self.ledger
    }
    pub fn credits_table(&self) -> &'a str {
        self.credits_table
    }
    pub fn instance(&self) -> &'a str {
        self.instance
    }
    pub fn region(&self) -> &'a str {
        self.region
    }
}
pub struct Quota<C, P, N> {
    client: Client,
    credits: Reservations<AwsLedger<C>>,
    credits_table: String,
    usage_table: String,
    instance: String,
    region: String,
    resolver: P,
    clock: N,
    owner: Arc<()>,
}
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    pub fn new(
        client: Client,
        configuration: Configuration,
        credit_policy: C,
        resolver: P,
        clock: N,
    ) -> Result<Self> {
        let Configuration {
            credits_table,
            usage_table,
            instance,
            region,
        } = configuration;
        if ![&credits_table, &usage_table, &instance, &region]
            .iter()
            .all(|s| id(s))
            || credits_table == usage_table
        {
            return Err(Error::invalid(
                "Distinct regional credits and usage tables are required",
            ));
        }
        let credits = Reservations::new(
            AwsLedger::new(client.clone(), credits_table.clone(), credit_policy)?,
            Limits {
                lots: 25,
                transaction_items: 100,
                usage_events: 10,
            },
        )?;
        Ok(Self {
            client,
            credits,
            credits_table,
            usage_table,
            instance,
            region,
            resolver,
            clock,
            owner: Arc::new(()),
        })
    }
    /// Downstream incoming financial writers must borrow this exact ledger,
    /// alongside their own owner/payment authorization and routing conditions.
    pub fn financial_binding(&self) -> FinancialBinding<'_, C> {
        FinancialBinding {
            owner: &self.owner,
            ledger: self.credits.ledger(),
            credits_table: &self.credits_table,
            instance: &self.instance,
            region: &self.region,
        }
    }
    pub fn require_financial_ledger(&self, binding: &FinancialBinding<'_, C>) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, binding.owner)
            || !std::ptr::eq(self.credits.ledger(), binding.ledger)
            || self.credits_table != binding.credits_table
            || self.instance != binding.instance
            || self.region != binding.region
        {
            return Err(Error::invalid(
                "Credit delivery and quota must use the same fixed regional financial ledger.",
            ));
        }
        Ok(())
    }
    fn now(&self) -> Result<Value> {
        let v = json!((self.clock)());
        if !instant(&v) {
            return Err(Error::invalid("Invalid managed usage observation time"));
        }
        Ok(v)
    }
    fn region(&self) -> Result<()> {
        if self.client.config().region().map(|r| r.as_ref()) != Some(self.region.as_str()) {
            return Err(Error::invalid("Quota client must use the data-home region"));
        }
        Ok(())
    }
    fn pk(&self, creator: &str, scope: &Value) -> String {
        format!("QUOTA#{}", hash(&json!([self.instance, creator, scope])))
    }
    fn control_pk(&self, creator: &str) -> String {
        format!("QUOTA-CREATOR#{}", hash(&json!([self.instance, creator])))
    }
    async fn get(&self, pk: &str, sk: &str) -> Result<Option<Value>> {
        let r = self
            .client
            .get_item()
            .table_name(&self.usage_table)
            .set_key(Some(document::item(&json!({"PK":pk,"SK":sk}))?))
            .consistent_read(true)
            .send()
            .await
            .map_err(read_error)?;
        r.item.map(document::document).transpose()
    }
    fn put(&self, v: Value, previous: Option<&Value>) -> Value {
        let mut p = json!({"TableName":self.usage_table,"Item":v,"ConditionExpression":if previous.is_some(){"#version = :version"}else{"attribute_not_exists(PK)"}});
        if let Some(prior) = previous {
            p["ExpressionAttributeNames"] = json!({"#version":"version"});
            p["ExpressionAttributeValues"] = json!({":version":prior["version"]});
        }
        json!({"Put":p})
    }
    async fn execute(&self, writes: Vec<Value>) -> Result<()> {
        let items = writes
            .iter()
            .map(document::transaction)
            .collect::<Result<Vec<_>>>()?;
        self.submit(items).await
    }
    async fn submit(&self, items: Vec<aws_sdk_dynamodb::types::TransactWriteItem>) -> Result<()> {
        self.client
            .transact_write_items()
            .set_transact_items(Some(items))
            .send()
            .await
            .map_err(|e| {
                let code = e
                    .as_service_error()
                    .and_then(|e| e.code())
                    .map(str::to_owned);
                Error {
                    message: e.to_string(),
                    conflict: code.as_deref().is_some_and(|c| {
                        [
                            "TransactionCanceledException",
                            "ConditionalCheckFailedException",
                            "TransactionConflictException",
                        ]
                        .contains(&c)
                    }),
                    service_code: code,
                }
            })?;
        Ok(())
    }
    fn guards(&self, v: &Value) -> Result<Vec<Value>> {
        let a = v
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 20)
            .ok_or_else(|| Error::invalid("Current authority revision guards are required"))?;
        for item in a {
            let c = &item["ConditionCheck"];
            if item.as_object().is_none_or(|o| o.len() != 1)
                || c["ConditionExpression"].as_str().is_none_or(str::is_empty)
                || !identifier(&c["TableName"])
                || c["TableName"] == self.credits_table
                || c["TableName"] == self.usage_table
                || !c["Key"].is_object()
            {
                return Err(Error::invalid(
                    "Current authority revision guards are required",
                ));
            }
        }
        Ok(a.clone())
    }
    fn ownership_guards(&self, p: &Value) -> Result<Vec<Value>> {
        match p.get("ownershipGuards").filter(|v| !v.is_null()) {
            Some(v) => v
                .as_array()
                .cloned()
                .ok_or_else(|| Error::invalid("Current authority revision guards are required")),
            None => self.guards(&p["guards"]),
        }
    }
    async fn policy(&self, creator: &str, at: Option<&Value>) -> Result<Value> {
        if !id(creator) {
            return Err(Error::invalid("Creator identity is required"));
        }
        self.region()?;
        let mut p = self
            .resolver
            .resolve(creator, at.and_then(Value::as_str))
            .await?;
        scope_key(&p["scope"])?;
        if p["scope"]["dataHomeRegion"] != self.region
            || !p["admissionAllowed"].is_boolean()
            || !valid_period(&p["deliveryPeriod"])
        {
            return Err(Error::invalid("Invalid regional quota policy"));
        }
        if p.get("initializationAllowed")
            .is_some_and(|v| !v.is_boolean())
        {
            return Err(Error::invalid("Invalid capacity initialization policy"));
        }
        if at.is_some_and(|at| !instant(at) || !contains(&p["deliveryPeriod"], at)) {
            return Err(Error::invalid("DELIVERY_PERIOD_RECONCILIATION_REQUIRED"));
        }
        required(&p["storageLimitBytes"], false)?;
        required(&p["deliveryLimitBytes"], false)?;
        if let Some(b) = truthy_field(&p, "deliveryBudget")
            && (!valid_period(&b["priorPeriod"])
                || b["priorPeriod"]["end"] != p["deliveryPeriod"]["start"]
                || b["priorPeriod"]["key"] == p["deliveryPeriod"]["key"]
                || !hex(&b["priorBaselineHash"]))
        {
            return Err(Error::invalid("Invalid shared delivery budget"));
        }
        if truthy_field(&p, "capacityBaselineHashes")
            .is_some_and(|h| !h.is_null() && (!hex(&h["storage"]) || !hex(&h["delivery"])))
        {
            return Err(Error::invalid(
                "Invalid protected capacity baseline identity",
            ));
        }
        self.guards(&p["guards"])?;
        if let Some(g) = p.get("deliverySelectionGuards") {
            let g = self.guards(g)?;
            if g.len() > 14 {
                return Err(Error::invalid(
                    "Delivery selection exceeds the bounded settlement contract",
                ));
            }
        }
        p["scope"] = scope_of(&p["scope"])?;
        p["deliveryPeriod"] = json!({"key":p["deliveryPeriod"]["key"],"start":p["deliveryPeriod"]["start"],"end":p["deliveryPeriod"]["end"]});
        Ok(p)
    }
    fn control_condition(&self, creator: &str, c: Option<&Value>) -> Value {
        let mut v = json!({"TableName":self.usage_table,"Key":{"PK":self.control_pk(creator),"SK":"ADMISSION"},"ConditionExpression":if c.is_some(){"#version = :version"}else{"attribute_not_exists(PK)"}});
        if let Some(c) = c {
            v["ExpressionAttributeNames"] = json!({"#version":"version"});
            v["ExpressionAttributeValues"] = json!({":version":c["version"]});
        }
        json!({"ConditionCheck":v})
    }
    fn control_write(&self, creator: &str, c: Option<&Value>) -> Result<Value> {
        let now = self.now()?;
        let next = if let Some(c) = c {
            set(
                c.clone(),
                json!({"version":sum(count(c,"version")?+1)?,"updatedAt":now}),
            )
        } else {
            json!({"PK":self.control_pk(creator),"SK":"ADMISSION","entityType":"MANAGED_CREATOR_QUOTA_CONTROL","schemaVersion":1,"instanceId":self.instance,"creatorId":creator,"dataHomeRegion":self.region,"version":1,"generation":0,"state":"OPEN","createdAt":now,"updatedAt":now,"history":[]})
        };
        Ok(self.put(next, c))
    }
    async fn counters(
        &self,
        creator: &str,
        scope: &Value,
        period: &Value,
        expected: Option<&Value>,
    ) -> Result<(Value, Value)> {
        let (s, d) = tokio::try_join!(
            self.counter(creator, scope, "storage", period),
            self.counter(creator, scope, "delivery", period)
        )?;
        let (s, d) = (
            s.ok_or_else(|| Error::invalid("CAPACITY_BASELINE_REQUIRED"))?,
            d.ok_or_else(|| Error::invalid("CAPACITY_BASELINE_REQUIRED"))?,
        );
        if expected.filter(|e| truthy(e)).is_some_and(|e| {
            s["baselineHash"] != e["storage"]
                || (e.get("delivery").is_some() && d["baselineHash"] != e["delivery"])
        }) {
            return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
        }
        Ok((s, d))
    }
    fn counter_revision(&self, c: &Value) -> Value {
        json!({"ConditionCheck":{"TableName":self.usage_table,"Key":{"PK":c["PK"],"SK":c["SK"]},"ConditionExpression":"#version = :version AND #baseline = :baseline","ExpressionAttributeNames":{"#version":"version","#baseline":"baselineHash"},"ExpressionAttributeValues":{":version":c["version"],":baseline":c["baselineHash"]}}})
    }
    async fn delivery_budget(
        &self,
        creator: &str,
        p: &Value,
        current: &Value,
    ) -> Result<(i128, i128, Option<Value>)> {
        if !truthy(&p["deliveryBudget"]) {
            return Ok((
                count(current, "usedBytes")?,
                count(current, "reservedBytes")?,
                None,
            ));
        }
        let b = &p["deliveryBudget"];
        let prior = self
            .counter(creator, &p["scope"], "delivery", &b["priorPeriod"])
            .await?
            .ok_or_else(|| Error::invalid("DELIVERY_BUDGET_BASELINE_REQUIRED"))?;
        if prior["baselineHash"] != b["priorBaselineHash"] {
            return Err(Error::invalid(
                "DELIVERY_BUDGET_BASELINE_RECONCILIATION_REQUIRED",
            ));
        }
        let used = integer(
            &sum(count(current, "usedBytes")? + count(&prior, "usedBytes")?)?,
            false,
        )?;
        let reserved = integer(
            &sum(count(current, "reservedBytes")? + count(&prior, "reservedBytes")?)?,
            false,
        )?;
        Ok((used, reserved, Some(prior)))
    }
    pub async fn reserve(&self, input: &Value) -> Result<Value> {
        let key = input
            .get("idempotencyKey")
            .filter(|v| !v.is_null())
            .unwrap_or(&input["reservationId"]);
        if !identifier(key)
            || !identifier(&input["operation"])
            || (input
                .get("idempotencyKey")
                .is_some_and(|v| !v.is_null() && *v != "")
                && input
                    .get("reservationId")
                    .is_some_and(|v| !v.is_null() && *v != "")
                && input["idempotencyKey"] != input["reservationId"])
        {
            return Err(Error::invalid(
                "A stable quota reservation identity is required",
            ));
        }
        let key = key.as_str().unwrap();
        let creator = input["creatorId"].as_str().unwrap_or("");
        let a = amounts(input, false)?;
        let request = request_hash(creator, key, &input["operation"], &a);
        let captured = self.control(creator).await?;
        if pinned(captured.as_ref()) {
            if let Some(scope) = captured.as_ref().and_then(|v| v.get("financialScope"))
                && let Some(r) = self.receipt(creator, scope, key).await?
            {
                return prove_request(&r, &request, key);
            }
            return Ok(denied("QUOTA_CREATOR_REMOVAL_PINNED"));
        }
        for attempt in 0..5 {
            let p = self.policy(creator, None).await?;
            let scope = &p["scope"];
            if let Some(r) = self.receipt(creator, scope, key).await? {
                return prove_request(&r, &request, key);
            }
            let control = self.control(creator).await?;
            if pinned(control.as_ref()) {
                return Ok(denied("QUOTA_CREATOR_REMOVAL_PINNED"));
            }
            let at = self.now()?;
            if p["admissionAllowed"] != true || !contains(&p["deliveryPeriod"], &at) {
                return Ok(denied(
                    p["reasonCode"].as_str().unwrap_or("QUOTA_ADMISSION_DENIED"),
                ));
            }
            let (storage, delivery) = self
                .counters(
                    creator,
                    scope,
                    &p["deliveryPeriod"],
                    truthy_field(&p, "capacityBaselineHashes"),
                )
                .await?;
            if count(&a, "storage")? > 0
                && integer(
                    &sum(count(&storage, "usedBytes")?
                        + count(&storage, "reservedBytes")?
                        + count(&a, "storage")?)?,
                    false,
                )? > count(&p, "storageLimitBytes")?
            {
                return Ok(denied("STORAGE_QUOTA_EXCEEDED"));
            }
            let (used, reserved, prior) = self.delivery_budget(creator, &p, &delivery).await?;
            if count(&a, "delivery")? > 0
                && integer(&sum(used + reserved + count(&a, "delivery")?)?, false)?
                    > count(&p, "deliveryLimitBytes")?
            {
                return Ok(denied("DELIVERY_QUOTA_EXCEEDED"));
            }
            let r = json!({"PK":self.pk(creator,scope),"SK":format!("RESERVATION#{}",hash(&json!(key))),"entityType":"MANAGED_USAGE_RESERVATION","schemaVersion":2,"creatorId":creator,"scope":scope,"operation":input["operation"],"key":key,"requestHash":request,"creditReservationId":format!("quota:{}",hash(&json!([self.instance,creator,key]))),"amounts":a,"period":p["deliveryPeriod"],"observedAt":at,"state":"RESERVED","version":1});
            let mut writes = vec![
                self.control_write(creator, control.as_ref())?,
                self.put(r.clone(), None),
            ];
            for (kind, counter) in [("storage", &storage), ("delivery", &delivery)] {
                writes.push(self.put(set(counter.clone(),json!({"reservedBytes":sum(count(counter,"reservedBytes")?+count(&a,kind)?)?,"version":sum(count(counter,"version")?+1)?})),Some(counter)));
            }
            if count(&a, "delivery")? > 0
                && let Some(prior) = &prior
            {
                writes.push(self.counter_revision(prior));
            }
            writes.extend(self.guards(&p["guards"])?);
            let result = if count(&a, "credits")? > 0 {
                let mut birth = vec![self.control_condition(creator, control.as_ref())];
                birth.extend(self.guards(&p["guards"])?);
                if count(&a, "delivery")? > 0
                    && let Some(prior) = &prior
                {
                    birth.push(self.counter_revision(prior));
                }
                self.credits.reserve(scope,&json!({"reservationId":r["creditReservationId"],"referenceId":r["creditReservationId"],"quantity":a["credits"],"observedAt":at,"additionalWrites":writes,"reserveIdentityGuards":birth})).await.map(|_|())
            } else {
                self.execute(writes).await
            };
            match result {
                Ok(()) => {
                    let persisted = self.receipt(creator, scope, key).await?.ok_or_else(|| {
                        Error::invalid("Managed quota reservation evidence is unavailable")
                    })?;
                    return prove_request(&persisted, &request, key);
                }
                Err(error) => {
                    if let Some(persisted) = self.receipt(creator, scope, key).await? {
                        return prove_request(&persisted, &request, key);
                    }
                    if error.message == "INSUFFICIENT_PROCESSING_CREDITS" {
                        return Ok(denied(&error.message));
                    }
                    if !retry(&error) || attempt == 4 {
                        return Err(error);
                    }
                }
            }
        }
        Err(Error::invalid("Managed quota contention"))
    }
    pub async fn settle(&self, input: &Value) -> Result<()> {
        if !identifier(&input["idempotencyKey"]) || !identifier(&input["operation"]) {
            return Err(Error::invalid(
                "A stable quota settlement identity is required",
            ));
        }
        let a = amounts(input, true)?;
        let observation = input.get("observedAt");
        if observation.is_some_and(|at| !instant(at))
            || (count(&a, "delivery")? > 0 && observation.is_none())
        {
            return Err(Error::invalid(
                "Measured delivery requires a trusted observation timestamp",
            ));
        }
        let creator = input["creatorId"].as_str().unwrap_or("");
        let key = input["idempotencyKey"].as_str().unwrap();
        let h = settlement_hash(&input["operation"], &a, observation);
        let archived = self.control(creator).await?;
        if let Some(c) = &archived
            && c["state"] == "FINALIZED"
            && let Some(scope) = c.get("financialScope")
        {
            let r = self.receipt(creator, scope, key).await?;
            if r.as_ref().is_none_or(|r| {
                r["state"] != "SETTLED"
                    || r["operation"] != input["operation"]
                    || r["settlement"]["hash"] != h
            }) {
                return Err(Error::invalid(
                    "A finalized Creator accepts only its exact already-settled financial fact",
                ));
            }
            return Ok(());
        }
        for attempt in 0..5 {
            let p = self.policy(creator, None).await?;
            let scope = &p["scope"];
            let saved = self
                .receipt(creator, scope, key)
                .await?
                .filter(|r| r["state"] != "CLOSED" && r["operation"] == input["operation"])
                .ok_or_else(|| Error::invalid("A matching owned quota reservation is required"))?;
            if saved["state"] == "SETTLED" {
                return prove_settlement(&saved, &h);
            }
            for kind in ["credits", "storage", "delivery"] {
                if required(&a[kind], kind == "storage")? > count(&saved["amounts"], kind)? {
                    return Err(Error::invalid("Usage exceeds the reservation"));
                }
            }
            let settled_at = self.now()?;
            let observed_at = observation.unwrap_or(&settled_at);
            if settled_at.as_str() < saved["observedAt"].as_str()
                || observed_at.as_str() > settled_at.as_str()
            {
                return Err(Error::invalid(
                    "Usage observation requires time reconciliation",
                ));
            }
            let mut period = saved["period"].clone();
            let mut selection = Vec::new();
            let mut expected_delivery = None;
            if count(&a, "delivery")? > 0 {
                let historic = self.policy(creator, Some(observed_at)).await?;
                if !same(&historic["scope"], scope) {
                    return Err(Error::invalid(
                        "Historical usage scope requires reconciliation",
                    ));
                }
                period = historic["deliveryPeriod"].clone();
                selection = historic
                    .get("deliverySelectionGuards")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                expected_delivery = historic
                    .get("capacityBaselineHashes")
                    .and_then(|v| v.get("delivery"))
                    .cloned();
            }
            let expected = truthy_field(&p, "capacityBaselineHashes").map(|b| {
                let mut e = json!({"storage":b["storage"]});
                if same(&saved["period"], &p["deliveryPeriod"]) {
                    e["delivery"] = b["delivery"].clone();
                }
                e
            });
            let (storage, delivery) = self
                .counters(creator, scope, &saved["period"], expected.as_ref())
                .await?;
            let same_period = same(&period, &saved["period"]);
            let target = if same_period {
                delivery.clone()
            } else {
                self.counter(creator, scope, "delivery", &period)
                    .await?
                    .ok_or_else(|| Error::invalid("CAPACITY_BASELINE_REQUIRED"))?
            };
            if expected_delivery
                .as_ref()
                .is_some_and(|b| *b != target["baselineHash"])
            {
                return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
            }
            let events = events(&saved, &a, observed_at)?;
            let mut settlement = json!({"amounts":a,"hash":h,"settledAt":settled_at,"observedAt":observed_at,"deliveryPeriod":period,"events":events});
            if observation.is_some() {
                settlement["observationProvided"] = json!(true);
            }
            let settled = set(
                saved.clone(),
                json!({"state":"SETTLED","version":2,"settlement":settlement}),
            );
            let next_storage = set(
                storage.clone(),
                json!({"usedBytes":sum(count(&storage,"usedBytes")?+required(&a["storage"],true)?)?,"reservedBytes":sum(count(&storage,"reservedBytes")?-count(&saved["amounts"],"storage")?)?,"version":sum(count(&storage,"version")?+1)?}),
            );
            let next_source = set(
                delivery.clone(),
                json!({"usedBytes":sum(count(&delivery,"usedBytes")?+if same_period{count(&a,"delivery")?}else{0})?,"reservedBytes":sum(count(&delivery,"reservedBytes")?-count(&saved["amounts"],"delivery")?)?,"version":sum(count(&delivery,"version")?+1)?}),
            );
            let control = self.control(creator).await?;
            if control.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
                return Err(Error::invalid(
                    "A finalized Creator accepts only its exact already-settled financial fact",
                ));
            }
            let mut writes = vec![
                self.control_write(creator, control.as_ref())?,
                self.put(settled, Some(&saved)),
                self.put(next_storage, Some(&storage)),
                self.put(next_source, Some(&delivery)),
            ];
            writes.extend(selection);
            if !same_period {
                writes.push(self.put(set(target.clone(),json!({"usedBytes":sum(count(&target,"usedBytes")?+count(&a,"delivery")?)?,"version":sum(count(&target,"version")?+1)?})),Some(&target)));
            }
            let result = if count(&saved["amounts"], "credits")? > 0 {
                self.credits.settle(scope,saved["creditReservationId"].as_str().unwrap(),&json!({"outcome":if count(&a,"credits")?>0{"COMMIT"}else{"RELEASE"},"quantityUsed":a["credits"],"usageEvents":events,"observedAt":settled_at,"additionalWrites":writes})).await.map(|_|())
            } else {
                for e in &events {
                    writes.extend(self.credits.ledger().prepare_usage(scope, e)?);
                }
                self.execute(writes).await
            };
            match result {
                Ok(()) => {
                    let current = self.receipt(creator, scope, key).await?.ok_or_else(|| {
                        Error::invalid("Managed quota settlement evidence is unavailable")
                    })?;
                    return prove_settlement(&current, &h);
                }
                Err(e) => {
                    if let Some(current) = self.receipt(creator, scope, key).await?
                        && current["state"] == "SETTLED"
                    {
                        return prove_settlement(&current, &h);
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
