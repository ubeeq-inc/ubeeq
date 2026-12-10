//! Scoped DynamoDB credit ledger and full multi-lot reservation persistence.
//! Business rules (eligible grants, expiration and tie ordering) are injected.
//! Construction binds a client/table; it does not establish account ownership,
//! creator authorization, admission or complete application readiness.
mod document;
mod evidence;
pub mod guards;
pub mod quota;
use aws_sdk_dynamodb::{
    Client,
    error::{ProvideErrorMetadata, SdkError},
};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::HashSet, sync::Arc};
use ubeeq_credit_reservations::{Error, Ledger, Limits, Result, canonical::hash, scope_of};

/// A failed observation never proves an accepting write conflict. Retain the
/// actual SDK service class without upgrading it into replay/readback evidence.
fn read_error<E: ProvideErrorMetadata>(e: SdkError<E>) -> Error {
    Error {
        message: e.to_string(),
        conflict: false,
        service_code: e
            .as_service_error()
            .and_then(|e| e.code())
            .map(str::to_owned),
    }
}

/// Validate the host's complete lot/event contract. Implementations must check
/// scoped fields, safe counters, timestamps, status and immutable grant fields.
/// Ordering must match the host's persisted allocation contract.
pub trait Policy {
    fn validate_lot(&self, lot: &Value) -> Result<()>;
    fn validate_event(&self, event: &Value) -> Result<()>;
    fn compare_lots(&self, a: &Value, b: &Value) -> Ordering;
}
pub struct AwsLedger<P> {
    client: Client,
    table: String,
    policy: P,
    owner: Arc<()>,
}
/// Private readback evidence, bound to one actual ledger and exact payload.
/// Neither serializable data nor a successful request can construct this type.
pub struct PendingIdentity {
    owner: Arc<()>,
    scope: String,
    fingerprint: String,
    event_id: Value,
    idempotency_key: Value,
}
impl<P: Policy> AwsLedger<P> {
    pub fn new(client: Client, table: impl Into<String>, policy: P) -> Result<Self> {
        let table = table.into();
        if table.trim().is_empty() {
            return Err(Error::invalid("A credit ledger table is required"));
        }
        Ok(Self {
            client,
            table,
            policy,
            owner: Arc::new(()),
        })
    }
    fn scope(&self, scope: &Value) -> Result<String> {
        scope_key(scope)
    }
    fn same_scope(&self, scope: &Value, actual: &Value) -> Result<()> {
        if self.scope(scope)? != self.scope(actual)? {
            return Err(Error::invalid("Billing persistence scope mismatch"));
        }
        Ok(())
    }
    async fn get(&self, scope: &Value, sk: &str) -> Result<Option<Value>> {
        let r = self
            .client
            .get_item()
            .table_name(&self.table)
            .set_key(Some(document::item(
                &json!({"PK":self.scope(scope)?,"SK":sk}),
            )?))
            .consistent_read(true)
            .send()
            .await
            .map_err(read_error)?;
        r.item.map(document::document).transpose()
    }
    fn put(&self, scope: &Value, sk: &str, mut value: Value) -> Result<Value> {
        value["PK"] = json!(self.scope(scope)?);
        value["SK"] = json!(sk);
        Ok(
            json!({"Put":{"TableName":self.table,"Item":value,"ConditionExpression":"attribute_not_exists(PK)"}}),
        )
    }
    fn receipt(&self, kind: &str, event: &Value, payload: &Value) -> Value {
        json!({"entityType":"BILLING_IDEMPOTENCY","schemaVersion":1,"kind":kind,"eventId":event["eventId"],"fingerprint":hash(payload)})
    }
    async fn prove_event(&self, r: &Value, a: &Value, phase: &str) -> Result<()> {
        let e = ubeeq_credit_reservations::event_for(r, a, phase)?;
        self.policy.validate_event(&e)?;
        let saved = self
            .get(r, &format!("EVENT#{}", string(&e, "eventId")?))
            .await?
            .ok_or_else(|| Error::invalid("Reservation event evidence is unavailable"))?;
        if saved["entityType"] != "BILLING_USAGE_EVENT" {
            return Err(Error::invalid("Reservation event evidence is unavailable"));
        }
        if hash(&without(&saved, &["PK", "SK", "entityType"])?) != hash(&e) {
            return Err(Error::invalid("Reservation event evidence conflicts"));
        }
        Ok(())
    }
    async fn verify_usage(&self, scope: &Value, event: &Value) -> Result<bool> {
        let event = clean(event)?;
        self.same_scope(scope, &event)?;
        self.policy.validate_event(&event)?;
        let receipt = self.receipt("EVENT", &event, &event);
        let Some(saved) = self
            .get(
                scope,
                &format!("IDEMPOTENCY#{}", string(&event, "idempotencyKey")?),
            )
            .await?
        else {
            return Ok(false);
        };
        if receipt
            .as_object()
            .unwrap()
            .iter()
            .any(|(k, v)| saved.get(k) != Some(v))
        {
            return Err(Error::invalid(
                "Billing idempotency payload conflicts with its receipt",
            ));
        }
        let Some(original) = self
            .get(scope, &format!("EVENT#{}", string(&event, "eventId")?))
            .await?
        else {
            return Ok(false);
        };
        Ok(original["entityType"] == "BILLING_USAGE_EVENT"
            && hash(&clean(&original)?) == hash(&event))
    }
    async fn capture(
        &self,
        scope: &Value,
        event: &Value,
        identity_put: Value,
        conditions: Vec<Value>,
        fingerprint: String,
        errors: (&str, &str),
    ) -> Result<PendingIdentity> {
        let expected = identity_put["Put"]["Item"].clone();
        let mut writes = vec![identity_put];
        writes.extend(guards::combine(&conditions)?);
        let failure = self.execute(writes).await.err();
        let saved = self.get(scope, string(&expected, "SK")?).await?;
        let Some(saved) = saved else {
            return Err(failure.unwrap_or_else(|| Error::invalid(errors.0)));
        };
        if hash(&saved) != hash(&expected) {
            return Err(Error::invalid(errors.1));
        }
        Ok(PendingIdentity {
            owner: self.owner.clone(),
            scope: self.scope(scope)?,
            fingerprint,
            event_id: event["eventId"].clone(),
            idempotency_key: event["idempotencyKey"].clone(),
        })
    }
    fn witness(
        &self,
        scope: &Value,
        event: &Value,
        fingerprint: &str,
        identity: &PendingIdentity,
        message: &str,
    ) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &identity.owner)
            || identity.scope != self.scope(scope)?
            || identity.fingerprint != fingerprint
            || identity.event_id != event["eventId"]
            || identity.idempotency_key != event["idempotencyKey"]
        {
            return Err(Error::invalid(message));
        }
        Ok(())
    }
}
impl<P: Policy> Ledger for AwsLedger<P> {
    type Effect = Value;
    type LotIdentity = PendingIdentity;
    type UsageIdentity = PendingIdentity;
    fn validate_limits(&self, limits: Limits) -> Result<()> {
        if limits.lots > 25 || limits.usage_events > 10 || limits.transaction_items > 100 {
            return Err(Error::invalid(
                "Credit limits exceed the durable DynamoDB reservation contract",
            ));
        }
        Ok(())
    }
    fn validate_scope(&self, scope: &Value) -> Result<()> {
        self.scope(scope).map(|_| ())
    }
    fn validate_event(&self, scope: &Value, event: &Value) -> Result<()> {
        self.same_scope(scope, event)?;
        self.policy.validate_event(event)
    }
    fn effects(&self, supplied: Option<&Value>) -> Result<Vec<Value>> {
        let empty = json!([]);
        let supplied = supplied
            .filter(|v| !v.is_null() && **v != false)
            .unwrap_or(&empty);
        let values = supplied
            .as_array()
            .ok_or_else(|| Error::invalid("Settlement effects must target other tables"))?;
        for item in values {
            let operation = item
                .as_object()
                .filter(|o| o.len() == 1)
                .and_then(|o| o.iter().next());
            let Some((kind, op)) = operation else {
                return Err(Error::invalid(
                    "Settlement effects must target other tables",
                ));
            };
            if !["Put", "Update", "Delete", "ConditionCheck"].contains(&kind.as_str())
                || op["TableName"].as_str().is_none_or(str::is_empty)
                || op["TableName"] == self.table
            {
                return Err(Error::invalid(
                    "Settlement effects must target other tables",
                ));
            }
        }
        Ok(values.clone())
    }
    fn identity_guards(&self, supplied: &Value) -> Result<Vec<Value>> {
        supplied
            .as_array()
            .cloned()
            .ok_or_else(|| Error::invalid("The current identity-birth guards are required"))
    }
    fn compare_lots(&self, a: &Value, b: &Value) -> Ordering {
        self.policy.compare_lots(a, b)
    }
    fn describe_effects(&self, effects: &[Value]) -> Value {
        json!(effects)
    }
    async fn reservation(&self, scope: &Value, id: &str) -> Result<Option<Value>> {
        self.read_reservation(scope, id).await
    }
    async fn lots(&self, scope: &Value) -> Result<Vec<Value>> {
        let pk = self.scope(scope)?;
        let mut cursor = None;
        let mut cursors = HashSet::new();
        let mut keys = HashSet::new();
        let mut lots = Vec::new();
        loop {
            let r = self
                .client
                .query()
                .table_name(&self.table)
                .key_condition_expression("PK = :pk AND begins_with(SK, :prefix)")
                .set_expression_attribute_values(Some(document::item(
                    &json!({":pk":pk,":prefix":"LOT#"}),
                )?))
                .consistent_read(true)
                .set_exclusive_start_key(cursor)
                .send()
                .await
                .map_err(read_error)?;
            for item in r.items.unwrap_or_default() {
                let item = document::document(item)?;
                let sk = format!("LOT#{}", string(&item, "lotId")?);
                if item["entityType"] != "BILLING_CREDIT_LOT"
                    || item["PK"] != pk
                    || item["SK"] != sk
                    || !keys.insert(sk)
                {
                    return Err(Error::invalid("Billing query returned an invalid record"));
                }
                self.same_scope(scope, &item)?;
                let mut lot = clean(&item)?;
                self.policy.validate_lot(&lot)?;
                version(&item)?;
                lot["version"] = item["version"].clone();
                lots.push(lot);
            }
            cursor = r.last_evaluated_key;
            if let Some(key) = &cursor {
                if !cursors.insert(hash(&document::document(key.clone())?)) {
                    return Err(Error::invalid("Billing query cursor repeated"));
                }
            } else {
                break;
            }
        }
        Ok(lots)
    }
    async fn lot(&self, scope: &Value, id: &str, identity: &str) -> Result<Value> {
        let item = self
            .get(scope, &format!("LOT#{id}"))
            .await?
            .ok_or_else(|| Error::invalid("Reservation lot evidence is unavailable"))?;
        if item["entityType"] != "BILLING_CREDIT_LOT"
            || item["lotId"] != id
            || self.scope(&item)? != self.scope(scope)?
            || item["grantIdentity"] != identity
            || self.grant_identity(&item)? != identity
            || version(&item).is_err()
        {
            return Err(Error::invalid("Reservation lot evidence is unavailable"));
        }
        self.policy.validate_lot(&item)?;
        without(&item, &["PK", "SK", "entityType", "grantIdentity"])
    }
    fn grant_identity(&self, lot: &Value) -> Result<String> {
        let mut identity = scope_of(lot)?;
        for k in [
            "lotId",
            "source",
            "originalQuantity",
            "grantedAt",
            "expiresAt",
            "grantPeriodKey",
            "documentId",
        ] {
            if let Some(v) = lot.get(k) {
                identity[k] = v.clone();
            }
        }
        Ok(hash(&identity))
    }
    fn prepare_reservation(
        &self,
        scope: &Value,
        reservation: &Value,
        initial: bool,
    ) -> Result<Value> {
        let mut value = reservation.clone();
        value["entityType"] = json!("BILLING_PROCESSING_RESERVATION");
        value["schemaVersion"] = json!(1);
        let mut put = self.put(
            scope,
            &format!("RESERVATION#{}", string(reservation, "reservationId")?),
            value,
        )?;
        if !initial {
            put["Put"]["ConditionExpression"] =
                json!("#state = :reserved AND reservationHash = :hash");
            put["Put"]["ExpressionAttributeNames"] = json!({"#state":"state"});
            put["Put"]["ExpressionAttributeValues"] =
                json!({":reserved":"RESERVED",":hash":reservation["reservationHash"]});
        }
        Ok(put)
    }
    fn absent_reservation(&self, scope: &Value, id: &str) -> Result<Value> {
        Ok(
            json!({"ConditionCheck":{"TableName":self.table,"Key":{"PK":self.scope(scope)?,"SK":format!("RESERVATION#{id}")},"ConditionExpression":"attribute_not_exists(PK)"}}),
        )
    }
    fn reserved_reservation(
        &self,
        scope: &Value,
        id: &str,
        reservation_hash: &str,
    ) -> Result<Value> {
        Ok(
            json!({"ConditionCheck":{"TableName":self.table,"Key":{"PK":self.scope(scope)?,"SK":format!("RESERVATION#{id}")},"ConditionExpression":"#state = :reserved AND reservationHash = :hash","ExpressionAttributeNames":{"#state":"state"},"ExpressionAttributeValues":{":reserved":"RESERVED",":hash":reservation_hash}}}),
        )
    }
    fn prepare_update(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
    ) -> Result<Vec<Value>> {
        let next = clean(next)?;
        let event = clean(event)?;
        for v in [previous, &next, &event] {
            self.same_scope(scope, v)?;
        }
        self.policy.validate_lot(previous)?;
        self.policy.validate_lot(&next)?;
        self.policy.validate_event(&event)?;
        transition(previous, &next, &event)?;
        let identity = self.grant_identity(previous)?;
        let ver = version(previous)?;
        if ver >= 9_007_199_254_740_991
            || identity != self.grant_identity(&next)?
            || event
                .get("lotId")
                .is_some_and(|v| !v.is_null() && v != "" && *v != next["lotId"])
        {
            return Err(Error::invalid("Credit lot update identity mismatch"));
        }
        let receipt = self.receipt(
            "UPDATE",
            &event,
            &json!({"previous":previous,"next":next,"event":event}),
        );
        let mut lot = next.clone();
        lot["entityType"] = json!("BILLING_CREDIT_LOT");
        lot["version"] = json!(ver + 1);
        lot["grantIdentity"] = json!(identity);
        let mut put = self.put(scope, &format!("LOT#{}", string(&next, "lotId")?), lot)?;
        put["Put"]["ConditionExpression"] =
            json!("#version = :version AND grantIdentity = :identity");
        put["Put"]["ExpressionAttributeNames"] = json!({"#version":"version"});
        put["Put"]["ExpressionAttributeValues"] = json!({":version":ver,":identity":identity});
        let mut saved_event = event.clone();
        saved_event["entityType"] = json!("BILLING_USAGE_EVENT");
        Ok(vec![
            self.put(
                scope,
                &format!("IDEMPOTENCY#{}", string(&event, "idempotencyKey")?),
                receipt,
            )?,
            self.put(
                scope,
                &format!("EVENT#{}", string(&event, "eventId")?),
                saved_event,
            )?,
            put,
        ])
    }
    fn prepare_transitions(
        &self,
        scope: &Value,
        previous: &Value,
        transitions: &[(Value, Value)],
    ) -> Result<Vec<Value>> {
        if transitions.is_empty() || transitions.len() > 2 {
            return Err(Error::invalid(
                "A credit lot transition group requires one or two events",
            ));
        }
        let mut items = Vec::new();
        let mut current = previous.clone();
        let mut identities = HashSet::new();
        let mut last = None;
        for (next, event) in transitions {
            if !identities.insert(event["idempotencyKey"].clone()) {
                return Err(Error::invalid(
                    "Credit transition events must have distinct identities",
                ));
            }
            let mut prepared = self.prepare_update(scope, &current, next, event)?;
            last = prepared.pop();
            items.extend(prepared);
            current = next.clone();
            current["version"] = previous["version"].clone();
        }
        items.push(last.unwrap());
        Ok(items)
    }
    fn prepare_usage(&self, scope: &Value, event: &Value) -> Result<Vec<Value>> {
        let event = clean(event)?;
        self.same_scope(scope, &event)?;
        self.policy.validate_event(&event)?;
        let mut value = event.clone();
        value["entityType"] = json!("BILLING_USAGE_EVENT");
        Ok(vec![
            self.put(
                scope,
                &format!("IDEMPOTENCY#{}", string(&event, "idempotencyKey")?),
                self.receipt("EVENT", &event, &event),
            )?,
            self.put(
                scope,
                &format!("EVENT#{}", string(&event, "eventId")?),
                value,
            )?,
        ])
    }
    async fn claim_update(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
        mut guards: Vec<Value>,
    ) -> Result<PendingIdentity> {
        if event["category"] != "PROCESSING_CREDITS_RESERVED"
            || event["sourceSystem"] != "processing-reservations"
            || event["eventId"] != event["idempotencyKey"]
        {
            return Err(Error::invalid(
                "An actual processing-reservation transition identity is required",
            ));
        }
        let items = self.prepare_update(scope, previous, next, event)?;
        let lot = &items[2]["Put"];
        let mut guard = json!({"TableName":lot["TableName"],"Key":{"PK":lot["Item"]["PK"],"SK":lot["Item"]["SK"]},"ConditionExpression":lot["ConditionExpression"]});
        for key in ["ExpressionAttributeNames", "ExpressionAttributeValues"] {
            if let Some(value) = lot.get(key) {
                guard[key] = value.clone();
            }
        }
        guards.push(json!({"ConditionCheck":guard}));
        self.capture(scope,event,items[0].clone(),guards,hash(&items[0]["Put"]["Item"]),("The actual immutable credit transition identity was not persisted","The complete immutable credit transition identity conflicts or requires reconciliation")).await
    }
    fn update_with_identity(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
        identity: &PendingIdentity,
    ) -> Result<Vec<Value>> {
        let items = self.prepare_update(scope, previous, next, event)?;
        self.witness(
            scope,
            event,
            &hash(&items[0]["Put"]["Item"]),
            identity,
            "The exact privately captured immutable credit transition identity is required",
        )?;
        Ok(items[1..].to_vec())
    }
    async fn claim_usage(
        &self,
        scope: &Value,
        event: &Value,
        guards: Vec<Value>,
    ) -> Result<PendingIdentity> {
        let items = self.prepare_usage(scope, event)?;
        let event = clean(event)?;
        self.capture(
            scope,
            &event,
            items[0].clone(),
            guards,
            hash(&event),
            (
                "The actual immutable usage identity receipt was not persisted",
                "The complete immutable usage identity receipt requires reconciliation",
            ),
        )
        .await
    }
    fn usage_with_identity(
        &self,
        scope: &Value,
        event: &Value,
        identity: &PendingIdentity,
    ) -> Result<Vec<Value>> {
        let items = self.prepare_usage(scope, event)?;
        let event = clean(event)?;
        self.witness(
            scope,
            &event,
            &hash(&event),
            identity,
            "The exact privately captured immutable usage identity is required",
        )?;
        Ok(items[1..].to_vec())
    }
    async fn execute(&self, effects: Vec<Value>) -> Result<()> {
        let items = effects
            .iter()
            .map(document::transaction)
            .collect::<Result<Vec<_>>>()?;
        self.client
            .transact_write_items()
            .set_transact_items(Some(items))
            .send()
            .await
            .map_err(|e| {
                use aws_sdk_dynamodb::error::ProvideErrorMetadata;
                let conflict = e
                    .as_service_error()
                    .and_then(|e| e.code())
                    .is_some_and(|s| {
                        [
                            "TransactionCanceledException",
                            "ConditionalCheckFailedException",
                        ]
                        .contains(&s)
                    });
                Error {
                    message: e.to_string(),
                    conflict,
                    service_code: e
                        .as_service_error()
                        .and_then(|e| e.code())
                        .map(str::to_owned),
                }
            })?;
        Ok(())
    }
}
pub fn scope_key(scope: &Value) -> Result<String> {
    let product = string(scope, "product")?;
    if product.is_empty()
        || product.len() > 64
        || !product.as_bytes()[0].is_ascii_uppercase()
        || !product
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(Error::invalid("Invalid billing scope"));
    }
    for key in ["environment", "dataHomeRegion", "spaceId"] {
        let s = string(scope, key)?;
        if !identifier(s) || s.contains('#') {
            return Err(Error::invalid("Invalid billing scope"));
        }
    }
    Ok(format!(
        "BILLING#{product}#{}#{}#{}",
        scope["environment"].as_str().unwrap(),
        scope["dataHomeRegion"].as_str().unwrap(),
        scope["spaceId"].as_str().unwrap()
    ))
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| Error::invalid("Invalid billing document"))
}
fn identifier(s: &str) -> bool {
    !s.trim_matches(|c|matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')).is_empty()&&s.encode_utf16().count()<=200
}
fn safe(v: &Value) -> Option<u64> {
    v.as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0. && *n <= 9_007_199_254_740_991.)
        .map(|n| n as u64)
}
fn version(v: &Value) -> Result<u64> {
    safe(&v["version"])
        .filter(|v| *v >= 1)
        .ok_or_else(|| Error::invalid("Invalid credit lot version"))
}
fn without(v: &Value, keys: &[&str]) -> Result<Value> {
    let mut v = v
        .as_object()
        .cloned()
        .ok_or_else(|| Error::invalid("Invalid billing document"))?;
    for key in keys {
        v.remove(*key);
    }
    Ok(Value::Object(v))
}
fn clean(v: &Value) -> Result<Value> {
    without(v, &["PK", "SK", "entityType", "version", "grantIdentity"])
}
fn transition(previous: &Value, next: &Value, event: &Value) -> Result<()> {
    if event["baseUnit"] != "CREDIT" || event["lotId"] != next["lotId"] {
        return Err(Error::invalid(
            "Credit transition requires a matching credit event",
        ));
    }
    let q = event["quantity"]
        .as_f64()
        .filter(|n| n.fract() == 0. && n.abs() <= 9_007_199_254_740_991.)
        .ok_or_else(|| Error::invalid("Invalid billing usage event"))? as i128;
    let expected = match event["category"].as_str() {
        Some("PROCESSING_CREDITS_RESERVED") => {
            if previous.get("status").is_some_and(|v| *v != "AVAILABLE")
                || event["observedAt"].as_str() < previous["grantedAt"].as_str()
                || event["observedAt"].as_str() >= previous["expiresAt"].as_str()
            {
                return Err(Error::invalid("Credit lot is not spendable"));
            }
            [0, q, 0, 0, 0]
        }
        Some("PROCESSING_CREDITS_COMMITTED") => [-q, -q, q, 0, 0],
        Some("PROCESSING_CREDITS_RELEASED") => [0, -q, 0, 0, 0],
        Some("PROCESSING_CREDITS_EXPIRED") => {
            if event["observedAt"].as_str() < previous["expiresAt"].as_str() {
                return Err(Error::invalid("Credit lot has not expired"));
            }
            [-q, 0, 0, q, 0]
        }
        Some("PROCESSING_CREDITS_ADJUSTMENT") => {
            if q > 0 {
                return Err(Error::invalid(
                    "Positive adjustments require a new credit lot",
                ));
            }
            [q, 0, 0, 0, -q]
        }
        _ => return Err(Error::invalid("Unsupported credit lot transition")),
    };
    let actual = [
        "remainingQuantity",
        "reservedQuantity",
        "spentQuantity",
        "expiredQuantity",
        "revokedQuantity",
    ]
    .map(|k| {
        safe(&next[k])
            .zip(safe(&previous[k]))
            .map(|(n, p)| n as i128 - p as i128)
    });
    if (event["category"] != "PROCESSING_CREDITS_ADJUSTMENT" && q <= 0)
        || actual.iter().zip(expected).any(|(a, e)| *a != Some(e))
    {
        return Err(Error::invalid(
            "Credit event quantity does not match lot transition",
        ));
    }
    Ok(())
}
