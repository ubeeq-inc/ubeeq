use super::*;
use std::collections::HashSet;
/// Complete actual financial inventory, privately bound to the capturing adapter.
/// There is deliberately no public constructor, mutation, or deserializer.
/// ```compile_fail
/// let forged = serde_json::from_value::<ubeeq_aws_credit::quota::RemovalCapture>(
///     serde_json::json!({"snapshot": {}, "blockers": []}));
/// ```
pub struct RemovalCapture {
    owner: Arc<()>,
    identity: Value,
    snapshot: Value,
    fingerprint: String,
    blockers: Vec<Value>,
    financial_hash: String,
    scope: Value,
    control: Option<Value>,
}
impl RemovalCapture {
    pub fn identity(&self) -> &Value {
        &self.identity
    }
    pub fn snapshot(&self) -> &Value {
        &self.snapshot
    }
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn blockers(&self) -> &[Value] {
        &self.blockers
    }
    /// Informational representation only; it cannot reconstruct this witness.
    pub fn observation(&self) -> Value {
        json!({"identity":self.identity,"snapshot":self.snapshot,"fingerprint":self.fingerprint,"blockers":self.blockers})
    }
}
/// A prepared removal retains its exact original financial facts and token hash.
/// ```compile_fail
/// let forged = serde_json::from_value::<ubeeq_aws_credit::quota::PreparedRemoval>(
///     serde_json::json!({"capture": {}, "tokenHash": "claimed"}));
/// ```
pub struct PreparedRemoval {
    capture: RemovalCapture,
    token_hash: String,
}
impl PreparedRemoval {
    pub fn capture(&self) -> &RemovalCapture {
        &self.capture
    }
}
/// Successful durable pin, specific to one adapter, Creator birth and generation.
/// ```compile_fail
/// let forged = serde_json::from_value::<ubeeq_aws_credit::quota::RemovalPin>(
///     serde_json::json!({"generation": 1, "state": "PINNED"}));
/// ```
pub struct RemovalPin {
    owner: Arc<()>,
    identity: Value,
    token_hash: String,
    scope: Value,
    generation: Value,
}
impl RemovalPin {
    pub fn identity(&self) -> &Value {
        &self.identity
    }
}
pub(super) fn original_scope(v: &Value) -> bool {
    v.is_object()
        && ["product", "environment", "dataHomeRegion", "spaceId"]
            .iter()
            .all(|k| {
                v[*k]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && js_trim(s) == s)
            })
}
pub(super) fn removal_key(i: &Value) -> String {
    hash(&json!([
        i["creatorId"],
        i["creatorCreatedAt"],
        i["creatorBirthFingerprint"],
        i["ownerUserId"],
        i["home"]["instanceId"],
        i["home"]["cellId"],
        i["home"]["region"],
        i["operationId"]
    ]))
}
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    pub(super) async fn financial_rows(&self, table: &str, pk: &str) -> Result<Vec<Value>> {
        // Validate each page before following its cursor, retaining complete rows.
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut cursors = HashSet::new();
        let mut cursor = None;
        loop {
            let page = self
                .client
                .query()
                .table_name(table)
                .consistent_read(true)
                .key_condition_expression("PK = :pk")
                .set_expression_attribute_values(Some(document::item(&json!({":pk":pk}))?))
                .set_exclusive_start_key(cursor)
                .send()
                .await
                .map_err(|e| Error::invalid(e.to_string()))?;
            for item in page.items.unwrap_or_default() {
                let row = document::document(item)?;
                if row["PK"] != pk || !row["SK"].is_string() || !seen.insert(row["SK"].clone()) {
                    return Err(Error::invalid(
                        "The complete financial inventory repeats or changes address",
                    ));
                }
                rows.push(row);
            }
            cursor = page.last_evaluated_key;
            if let Some(key) = &cursor {
                if !cursors.insert(hash(&document::document(key.clone())?)) {
                    return Err(Error::invalid(
                        "The complete financial inventory repeats a page",
                    ));
                }
            } else {
                break;
            }
        }
        rows.sort_by(|a, b| {
            self.resolver
                .compare(a["SK"].as_str().unwrap(), b["SK"].as_str().unwrap())
        });
        Ok(rows)
    }
    async fn archived_storage_counter(
        &self,
        creator: &str,
        scope: &Value,
        period: Option<&Value>,
    ) -> Result<Option<Value>> {
        if let Some(period) = period {
            return self.counter(creator, scope, "storage", period).await;
        }
        let pk = self.pk(creator, scope);
        let value = self.get(&pk, "STORAGE").await?;
        let marker = self.get(&pk, "BASELINE#STORAGE").await?;
        if value.is_none() && marker.is_none() {
            return Ok(None);
        }
        let (Some(v), Some(m)) = (value, marker) else {
            return Err(Error::invalid(
                "The actual archived storage/baseline pair differs",
            ));
        };
        if v["PK"] != pk
            || v["SK"] != "STORAGE"
            || v["entityType"] != "MANAGED_USAGE_CAPACITY"
            || v["schemaVersion"] != 2
            || v["creatorId"] != creator
            || !same(&v["scope"], scope)
            || v["kind"] != "storage"
            || v.get("period") != Some(&Value::Null)
            || count(&v, "version").is_err()
            || count(&v, "version")? < 1
            || !hex(&v["baselineHash"])
            || m["entityType"] != "MANAGED_USAGE_BASELINE"
            || m["schemaVersion"] != 2
            || m["version"] != 1
            || m["baselineHash"] != v["baselineHash"]
        {
            return Err(Error::invalid(
                "The actual archived storage/baseline pair differs",
            ));
        }
        required(&v["usedBytes"], false)?;
        required(&v["reservedBytes"], false)?;
        Ok(Some(v))
    }
    pub(super) async fn removal_capture(&self, identity: &Value) -> Result<RemovalCapture> {
        if self.region().is_err() {
            return Err(Error::invalid(
                "The actual pinned financial data-home region is required",
            ));
        }
        let creator = identity["creatorId"].as_str().unwrap();
        for _ in 0..5 {
            let before = self.control(creator).await?;
            let (scope, policy_guards, period) = match self.policy(creator, None).await {
                Ok(p) => (
                    p["scope"].clone(),
                    self.ownership_guards(&p)?,
                    Some(p["deliveryPeriod"].clone()),
                ),
                Err(e) => {
                    let Some(c) = before
                        .as_ref()
                        .filter(|c| c["state"] == "FINALIZED" && c.get("financialScope").is_some())
                    else {
                        return Err(e);
                    };
                    let scope = c["financialScope"].clone();
                    if self
                        .get(&self.pk(creator, &scope), "STORAGE")
                        .await?
                        .is_some_and(|s| s.get("period") != Some(&Value::Null))
                    {
                        return Err(Error::invalid(
                            "The original archived storage period differs",
                        ));
                    }
                    (scope, vec![], None)
                }
            };
            let quota_records = self
                .financial_rows(&self.usage_table, &self.pk(creator, &scope))
                .await?;
            let credit_records = self
                .financial_rows(&self.credits_table, &scope_key(&scope)?)
                .await?;
            let lots = self.credits.ledger().lots(&scope).await?;
            let cancellations = self.removal_cancellations(creator).await?;
            let after = self.control(creator).await?;
            if hash(&json!(before)) != hash(&json!(after)) {
                continue;
            }
            let mut blockers = Vec::new();
            for row in &quota_records {
                match row["entityType"].as_str() {
                    Some("MANAGED_USAGE_RESERVATION") => {
                        let key = row["key"].as_str().ok_or_else(||Error::invalid("The original financial reservation identity is unavailable"))?;
                        let actual = self.receipt(creator,&scope,key).await?;
                        let actual = actual.as_ref().filter(|a|same(a,row)).ok_or_else(||Error::invalid("The original quota receipt changed while loading"))?;
                        if actual["state"] == "RESERVED" { blockers.push(json!({"code":"QUOTA_RESERVATION_PENDING","id":actual["key"],"details":{"operation":actual["operation"],"amounts":actual["amounts"],"period":actual["period"]}})); }
                    }
                    Some("MANAGED_STORAGE_RESERVATION_CLOSED" | "MANAGED_UNISSUED_RESERVATION_CLOSED") => {
                        let key = row["key"].as_str().ok_or_else(||Error::invalid("The actual physical closure requires reconciliation"))?;
                        if self.receipt(creator,&scope,key).await?.is_none() { return Err(Error::invalid("The actual physical closure requires reconciliation")); }
                    }
                    Some("MANAGED_USAGE_CAPACITY") => {
                        if row["creatorId"] != creator || !same(&row["scope"],&scope) || count(row,"usedBytes").is_err() || count(row,"reservedBytes").is_err() {
                            return Err(Error::invalid("The original full quota capacity requires reconciliation"));
                        }
                        let observed = if row["kind"] == "storage" { self.archived_storage_counter(creator,&scope,period.as_ref()).await? }
                        else if row["kind"] == "delivery" {
                            let p = &row["period"];
                            if !p.is_object() || !["key","start","end"].iter().all(|k|p[*k].is_string()) { return Err(Error::invalid("The actual historical delivery period requires reconciliation")); }
                            let saved = json!({"key":p["key"],"start":p["start"],"end":p["end"]});
                            if !valid_period(&saved) { return Err(Error::invalid("The actual historical delivery period differs")); }
                            self.counter(creator,&scope,"delivery",&saved).await?
                        } else { None };
                        if observed.as_ref().is_none_or(|o|!same(o,row)) { return Err(Error::invalid("The actual capacity/baseline pair changed")); }
                        if count(row,"reservedBytes")? > 0 { blockers.push(json!({"code":"QUOTA_CAPACITY_RESERVED","id":row["SK"],"details":{"reservedBytes":row["reservedBytes"]}})); }
                        if row["kind"] == "storage" && count(row,"usedBytes")? > 0 { blockers.push(json!({"code":"QUOTA_STORAGE_USAGE_REMAINS","id":row["SK"],"details":{"usedBytes":row["usedBytes"]}})); }
                    }
                    Some("MANAGED_OWNED_STORAGE_REMOVAL") => {
                        let key = row["originalIdempotencyKey"].as_str().ok_or_else(||Error::invalid("The original storage-removal source key requires reconciliation"))?;
                        if self.owned_removal(creator,&scope,key).await?.as_ref().is_none_or(|o|!same(o,row)) { return Err(Error::invalid("The original full storage-removal record changed")); }
                    }
                    Some("MANAGED_USAGE_BASELINE") => {
                        if !row["SK"].as_str().is_some_and(|s|quota_records.iter().any(|c|c["SK"] == s.chars().skip("BASELINE#".len()).collect::<String>() && c["entityType"] == "MANAGED_USAGE_CAPACITY")) {
                            return Err(Error::invalid("A capacity baseline has no actual original counter"));
                        }
                    }
                    _ => blockers.push(json!({"code":"QUOTA_HISTORY_RECONCILIATION_REQUIRED","id":row["SK"],"details":{"entityType":row["entityType"]}})),
                }
            }
            for lot in &lots {
                if count(lot, "reservedQuantity")? > 0 {
                    blockers.push(json!({"code":"CREDIT_LOT_RESERVED","id":lot["lotId"],"details":{"reservedQuantity":lot["reservedQuantity"],"source":lot["source"]}}));
                }
                blockers.extend(
                    self.resolver
                        .removal_lot_blockers(lot, self.now()?.as_str().unwrap())?,
                );
            }
            for row in &credit_records {
                if row["entityType"] == "BILLING_PROCESSING_RESERVATION" {
                    let key = row["reservationId"].as_str().ok_or_else(|| {
                        Error::invalid("The original processing reservation key differs")
                    })?;
                    let actual = self.credits.get(&scope, key).await?;
                    let actual = actual
                        .as_ref()
                        .filter(|a| {
                            a["state"] == row["state"]
                                && a["quantity"] == row["quantity"]
                                && same(&a["allocations"], &row["allocations"])
                        })
                        .ok_or_else(|| {
                            Error::invalid("The actual financial reservation changed while loading")
                        })?;
                    if actual["state"] == "RESERVED" {
                        blockers.push(json!({"code":"FINANCIAL_CREDIT_RESERVATION_PENDING","id":actual["reservationId"],"details":{"quantity":actual["quantity"]}}));
                    }
                } else if !matches!(
                    row["entityType"].as_str(),
                    Some("BILLING_CREDIT_LOT" | "BILLING_USAGE_EVENT" | "BILLING_IDEMPOTENCY")
                ) {
                    blockers.push(json!({"code":"FINANCIAL_HISTORY_RECONCILIATION_REQUIRED","id":row["SK"],"details":{"entityType":row["entityType"]}}));
                }
            }
            let financial = json!({"scope":scope,"quotaRecords":quota_records,"creditRecords":credit_records,"lots":lots,"removalCancellations":cancellations});
            let financial_hash = hash(&financial);
            let snapshot = set(
                financial,
                json!({"kind":"managed-regional-quota","instanceId":self.instance,"dataHomeRegion":self.region,"removalControl":after}),
            );
            let fingerprint = hash(&snapshot);
            let mut writes = vec![self.control_condition(creator, after.as_ref())];
            writes.extend(policy_guards);
            match self.execute(writes).await {
                Ok(()) => {
                    return Ok(RemovalCapture {
                        owner: self.owner.clone(),
                        identity: identity.clone(),
                        snapshot,
                        fingerprint,
                        blockers,
                        financial_hash,
                        scope,
                        control: after,
                    });
                }
                Err(e) if retry(&e) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(Error::invalid(
            "The actual financial inventory changed while loading",
        ))
    }
    fn removal_proof(&self, capture: &RemovalCapture, identity: &Value) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &capture.owner)
            || removal_key(&capture.identity) != removal_key(identity)
            || hash(&capture.snapshot) != capture.fingerprint
        {
            return Err(Error::invalid(
                "The exact privately captured original financial inventory is required",
            ));
        }
        Ok(())
    }
    pub(super) fn new_removal_control(
        &self,
        identity: &Value,
        token: &str,
        scope: &Value,
        prior: Option<&Value>,
        now: &Value,
        state: &str,
    ) -> Result<Value> {
        let mut history = prior
            .map(|c| c["history"].as_array().unwrap().clone())
            .unwrap_or_default();
        if let Some(prior) = prior {
            let mut p = prior.clone();
            p.as_object_mut().unwrap().remove("history");
            history.push(p);
        }
        Ok(
            json!({"PK":self.control_pk(identity["creatorId"].as_str().unwrap()),"SK":"ADMISSION","entityType":"MANAGED_CREATOR_QUOTA_CONTROL","schemaVersion":1,"instanceId":self.instance,"creatorId":identity["creatorId"],"dataHomeRegion":self.region,"version":sum(prior.map(|c|count(c,"version")).transpose()?.unwrap_or(0)+1)?,"generation":sum(prior.map(|c|count(c,"generation")).transpose()?.unwrap_or(0)+1)?,"state":state,"identity":identity,"tokenHash":token,"financialScope":scope,"createdAt":now,"updatedAt":now,"history":history}),
        )
    }
    pub async fn prepare_creator_removal(&self, input: &Value) -> Result<PreparedRemoval> {
        let (identity, token_hash) = self.removal_input(input)?;
        let capture = self.removal_capture(&identity).await?;
        self.removal_proof(&capture, &identity)?;
        Ok(PreparedRemoval {
            capture,
            token_hash,
        })
    }
    pub async fn pin_creator_removal(&self, prepared: &PreparedRemoval) -> Result<RemovalPin> {
        let proof = &prepared.capture;
        let identity = &proof.identity;
        let creator = identity["creatorId"].as_str().unwrap();
        self.removal_proof(proof, identity)?;
        for attempt in 0..5 {
            let control = self.control(creator).await?;
            if self
                .removal_cancellation(identity, &prepared.token_hash)
                .await?
                .is_some()
                || self.legacy_removal_released(control.as_ref(), identity, &prepared.token_hash)?
            {
                return Err(Error::invalid(
                    "The original Creator removal operation is permanently canceled",
                ));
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
            let generation;
            if pinned(control.as_ref()) {
                let c = control.as_ref().unwrap();
                if c.get("identity")
                    .is_none_or(|i| removal_key(i) != removal_key(identity))
                    || c["tokenHash"] != prepared.token_hash
                    || !same(&c["financialScope"], &proof.scope)
                {
                    return Err(Error::invalid(
                        "Another actual removal operation owns this financial fence",
                    ));
                }
                generation = c["generation"].clone();
            } else {
                let policy = self.policy(creator, None).await?;
                let current = self.removal_capture(identity).await?;
                self.removal_proof(&current, identity)?;
                if current.financial_hash != proof.financial_hash
                    || hash(&json!(control)) != hash(&json!(proof.control))
                    || !same(&policy["scope"], &proof.scope)
                {
                    return Err(Error::invalid(
                        "The original financial facts/owner changed before pinning",
                    ));
                }
                let next = self.new_removal_control(
                    identity,
                    &prepared.token_hash,
                    &proof.scope,
                    control.as_ref(),
                    &self.now()?,
                    "PINNED",
                )?;
                generation = next["generation"].clone();
                let mut writes = vec![
                    self.put(next, control.as_ref()),
                    self.cancellation_absent(identity),
                ];
                writes.extend(self.ownership_guards(&policy)?);
                match self.execute(writes).await {
                    Ok(()) => {}
                    Err(e) if retry(&e) && attempt < 4 => continue,
                    Err(e) => return Err(e),
                }
            }
            if integer(&generation, false)? == 0 {
                return Err(Error::invalid(
                    "The original financial removal pin is unavailable",
                ));
            }
            return Ok(RemovalPin {
                owner: self.owner.clone(),
                identity: identity.clone(),
                token_hash: prepared.token_hash.clone(),
                scope: proof.scope.clone(),
                generation,
            });
        }
        Err(Error::invalid(
            "The original financial removal pin is unavailable",
        ))
    }
    async fn current_pin(&self, pin: &RemovalPin) -> Result<Value> {
        if !Arc::ptr_eq(&pin.owner, &self.owner) {
            return Err(Error::invalid(
                "The original pinned financial birth/operation ended or changed",
            ));
        }
        let c = self
            .control(pin.identity["creatorId"].as_str().unwrap())
            .await?;
        c.filter(|c| {
            pinned(Some(c))
                && c["generation"] == pin.generation
                && c.get("identity")
                    .is_some_and(|i| removal_key(i) == removal_key(&pin.identity))
                && c["tokenHash"] == pin.token_hash
                && same(&c["financialScope"], &pin.scope)
        })
        .ok_or_else(|| {
            Error::invalid("The original pinned financial birth/operation ended or changed")
        })
    }
    pub async fn inspect_removal_pin(&self, pin: &RemovalPin) -> Result<RemovalCapture> {
        self.current_pin(pin).await?;
        let captured = self.removal_capture(&pin.identity).await?;
        self.removal_proof(&captured, &pin.identity)?;
        let latest = self.current_pin(pin).await?;
        if hash(&json!(captured.control)) != hash(&latest) {
            return Err(Error::invalid("The actual pinned financial facts changed"));
        }
        Ok(captured)
    }
    async fn assert_removal(
        &self,
        pin: &RemovalPin,
        captured: &RemovalCapture,
    ) -> Result<RemovalCapture> {
        self.removal_proof(captured, &pin.identity)?;
        self.current_pin(pin).await?;
        let actual = self.removal_capture(&pin.identity).await?;
        self.removal_proof(&actual, &pin.identity)?;
        let latest = self.current_pin(pin).await?;
        if actual.financial_hash != captured.financial_hash
            || hash(&json!(actual.control)) != hash(&latest)
        {
            return Err(Error::invalid("The actual pinned financial facts changed"));
        }
        Ok(actual)
    }
    pub async fn assert_current_removal(
        &self,
        pin: &RemovalPin,
        captured: &RemovalCapture,
    ) -> Result<()> {
        self.assert_removal(pin, captured).await.map(|_| ())
    }
    pub async fn finalize_creator_removal(
        &self,
        pin: &RemovalPin,
        captured: &RemovalCapture,
    ) -> Result<()> {
        for attempt in 0..5 {
            let observed = self.assert_removal(pin, captured).await?;
            if !observed.blockers.is_empty() {
                return Err(Error::invalid(
                    "Actual unresolved financial facts prevent Creator removal",
                ));
            }
            let control = self.current_pin(pin).await?;
            if hash(&control) != hash(&json!(observed.control)) {
                return Err(Error::invalid("The actual pinned financial facts changed"));
            }
            if control["state"] == "FINALIZED" {
                return Ok(());
            }
            let policy = self
                .policy(pin.identity["creatorId"].as_str().unwrap(), None)
                .await?;
            let now = self.now()?;
            let next = set(
                control.clone(),
                json!({"state":"FINALIZED","finalizedAt":now,"updatedAt":now,"version":sum(count(&control,"version")?+1)?}),
            );
            let mut writes = vec![self.put(next, Some(&control))];
            writes.extend(self.ownership_guards(&policy)?);
            match self.execute(writes).await {
                Ok(()) => return Ok(()),
                Err(e) if retry(&e) && attempt < 4 => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    pub async fn release_creator_removal(&self, pin: &RemovalPin, input: &Value) -> Result<()> {
        // Unlike serializable input, this handle proves which accepting adapter
        // owns the pin. Also require the exact original input for cancellation.
        if !Arc::ptr_eq(&pin.owner, &self.owner) {
            return Err(Error::invalid(
                "The original pinned financial birth/operation ended or changed",
            ));
        }
        let (identity, token) = self.removal_input(input)?;
        if removal_key(&identity) != removal_key(&pin.identity) || token != pin.token_hash {
            return Err(Error::invalid(
                "The original canceled Creator removal birth/home/token differs",
            ));
        }
        let control = self
            .control(identity["creatorId"].as_str().unwrap())
            .await?;
        if control.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
            return Err(Error::invalid(
                "A finalized Creator financial fence cannot be released.",
            ));
        }
        if self
            .removal_cancellation(&identity, &token)
            .await?
            .is_some()
        {
            return Ok(());
        }
        self.current_pin(pin).await?;
        self.cancel_creator_removal(input).await.map(|_| ())
    }
}
