//! Durable multi-lot credit reservations. The ledger supplies current, scoped,
//! validated evidence and atomic effects; the host owns admission and policy.
//! Inert identity receipts never mean a reservation or event was accepted.
pub mod canonical;
use canonical::hash;
use serde_json::{Value, json};
use std::future::Future;

#[derive(Clone, Debug)]
pub struct Error {
    pub message: String,
    pub conflict: bool,
    /// Original provider class, retained for an outer coordinator's retry policy.
    /// This does not broaden credit-only conditional replay/readback.
    pub service_code: Option<String>,
}
impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: false,
            service_code: None,
        }
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: true,
            service_code: None,
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Copy)]
pub struct Limits {
    pub lots: usize,
    pub transaction_items: usize,
    pub usage_events: usize,
}
/// All reads must prove the original full scoped records, lot identity,
/// allocation/event evidence and versions. Preparing effects validates the
/// host's lot/event policy and returns indivisible provider transaction plans.
/// Identity witnesses must be privately bound to this same actual ledger and
/// exact immutable readback; request DTOs cannot construct them.
pub trait Ledger {
    type Effect: Clone;
    type LotIdentity;
    type UsageIdentity;
    fn validate_scope(&self, scope: &Value) -> Result<()>;
    fn validate_limits(&self, limits: Limits) -> Result<()>;
    fn validate_event(&self, scope: &Value, event: &Value) -> Result<()>;
    fn effects(&self, supplied: Option<&Value>) -> Result<Vec<Self::Effect>>;
    fn identity_guards(&self, supplied: &Value) -> Result<Vec<Self::Effect>>;
    fn compare_lots(&self, a: &Value, b: &Value) -> std::cmp::Ordering;
    fn describe_effects(&self, effects: &[Self::Effect]) -> Value;
    fn reservation(&self, scope: &Value, id: &str) -> impl Future<Output = Result<Option<Value>>>;
    fn lots(&self, scope: &Value) -> impl Future<Output = Result<Vec<Value>>>;
    fn lot(
        &self,
        scope: &Value,
        id: &str,
        grant_identity: &str,
    ) -> impl Future<Output = Result<Value>>;
    fn grant_identity(&self, lot: &Value) -> Result<String>;
    fn prepare_reservation(
        &self,
        scope: &Value,
        reservation: &Value,
        initial: bool,
    ) -> Result<Self::Effect>;
    fn absent_reservation(&self, scope: &Value, id: &str) -> Result<Self::Effect>;
    fn reserved_reservation(
        &self,
        scope: &Value,
        id: &str,
        reservation_hash: &str,
    ) -> Result<Self::Effect>;
    fn prepare_update(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
    ) -> Result<Vec<Self::Effect>>;
    fn prepare_transitions(
        &self,
        scope: &Value,
        previous: &Value,
        transitions: &[(Value, Value)],
    ) -> Result<Vec<Self::Effect>>;
    fn prepare_usage(&self, scope: &Value, event: &Value) -> Result<Vec<Self::Effect>>;
    fn claim_update(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
        guards: Vec<Self::Effect>,
    ) -> impl Future<Output = Result<Self::LotIdentity>>;
    fn update_with_identity(
        &self,
        scope: &Value,
        previous: &Value,
        next: &Value,
        event: &Value,
        identity: &Self::LotIdentity,
    ) -> Result<Vec<Self::Effect>>;
    fn claim_usage(
        &self,
        scope: &Value,
        event: &Value,
        guards: Vec<Self::Effect>,
    ) -> impl Future<Output = Result<Self::UsageIdentity>>;
    fn usage_with_identity(
        &self,
        scope: &Value,
        event: &Value,
        identity: &Self::UsageIdentity,
    ) -> Result<Vec<Self::Effect>>;
    fn execute(&self, effects: Vec<Self::Effect>) -> impl Future<Output = Result<()>>;
}
pub struct Reservations<L> {
    ledger: L,
    limits: Limits,
}
impl<L: Ledger> Reservations<L> {
    pub fn new(ledger: L, limits: Limits) -> Result<Self> {
        if limits.lots == 0 || limits.transaction_items < 3 || limits.usage_events == 0 {
            return Err(Error::invalid(
                "A bounded credit transaction contract is required",
            ));
        }
        ledger.validate_limits(limits)?;
        Ok(Self { ledger, limits })
    }
    /// The same bound ledger, for a trusted coordinator's coupled evidence.
    pub fn ledger(&self) -> &L {
        &self.ledger
    }
    pub async fn get(&self, scope: &Value, id: &str) -> Result<Option<Value>> {
        if !identifier(id) {
            return Err(Error::invalid("Invalid reservation identity"));
        }
        self.ledger.validate_scope(scope)?;
        self.ledger.reservation(scope, id).await
    }
    pub async fn reserve(&self, scope: &Value, input: &Value) -> Result<Value> {
        let id = input["reservationId"].as_str().filter(|s| identifier(s));
        let reference = input["referenceId"].as_str().filter(|s| identifier(s));
        let quantity = safe(&input["quantity"]).filter(|n| *n > 0);
        let (Some(id), Some(reference), Some(quantity)) = (id, reference, quantity) else {
            return Err(Error::invalid("Invalid credit reservation request"));
        };
        let effects = self.ledger.effects(input.get("additionalWrites"))?;
        let effects_hash = hash(&self.ledger.describe_effects(&effects));
        let mut request = scope_of(scope)?;
        extend(
            &mut request,
            json!({"reservationId":id,"quantity":quantity,"referenceId":reference}),
        )?;
        let request_hash = hash(&request);
        if let Some(saved) = self.get(scope, id).await? {
            prove_request(&saved, &request_hash, &effects_hash)?;
            return Ok(saved);
        }
        let at = input["observedAt"].clone();
        let mut reservation = scope_of(scope)?;
        extend(
            &mut reservation,
            json!({"reservationId":id,"quantity":quantity,"referenceId":reference,"createdAt":at,"requestHash":request_hash,"reserveEffectsHash":effects_hash,"reservationHash":"","allocations":[],"state":"RESERVED"}),
        )?;
        let validation = event_for(
            &reservation,
            &json!({"lotId":"validation","quantity":quantity,"grantIdentity":""}),
            "RESERVE",
        )?;
        self.ledger.validate_event(scope, &validation)?;
        let mut available = self
            .ledger
            .lots(scope)
            .await?
            .into_iter()
            .filter(|lot| {
                lot.get("status").is_none_or(|v| v == "AVAILABLE")
                    && lot["grantedAt"].as_str() <= at.as_str()
                    && lot["expiresAt"].as_str() > at.as_str()
                    && lot["remainingQuantity"].as_f64() > lot["reservedQuantity"].as_f64()
            })
            .collect::<Vec<_>>();
        available.sort_by(|a, b| self.ledger.compare_lots(a, b));
        let mut remaining = quantity;
        let mut plans = Vec::new();
        let mut allocations = Vec::new();
        for lot in available {
            let remaining_lot = number(&lot, "remainingQuantity")?;
            let reserved = number(&lot, "reservedQuantity")?;
            let amount = remaining.min(
                remaining_lot
                    .checked_sub(reserved)
                    .ok_or_else(|| Error::invalid("Invalid processing credit lot"))?,
            );
            let allocation = json!({"lotId":lot["lotId"],"quantity":amount,"grantIdentity":self.ledger.grant_identity(&lot)?});
            allocations.push(allocation.clone());
            if allocations.len() > self.limits.lots {
                return Err(Error::invalid("Reservation exceeds atomic lot limit"));
            }
            let mut next = lot.clone();
            next["reservedQuantity"] = json!(reserved + amount);
            plans.push((lot, next, allocation));
            remaining -= amount;
            if remaining == 0 {
                break;
            }
        }
        if remaining != 0 {
            return Err(Error::invalid("INSUFFICIENT_PROCESSING_CREDITS"));
        }
        reservation["allocations"] = json!(allocations);
        let count = 1 + plans.len() * 3 + effects.len();
        if count > self.limits.transaction_items + 1 {
            return Err(Error::invalid(
                "Reservation exceeds atomic transaction limit",
            ));
        }
        if count == self.limits.transaction_items + 1 {
            if input["reserveIdentityGuards"]
                .as_array()
                .is_none_or(Vec::is_empty)
            {
                return Err(Error::invalid(
                    "The actual maximum reservation requires current identity-birth guards",
                ));
            }
            reservation["reserveAttemptHash"] = json!(hash(
                &json!({"requestHash":request_hash,"createdAt":at,"reserveEffectsHash":effects_hash,"allocations":allocations,"transitions":plans.iter().map(|(previous,next,_)|json!({"previous":previous,"next":next})).collect::<Vec<_>>()})
            ));
        }
        let mut writes = Vec::new();
        for (previous, next, allocation) in &plans {
            writes.extend(self.ledger.prepare_update(
                scope,
                previous,
                next,
                &event_for(&reservation, allocation, "RESERVE")?,
            )?);
        }
        reservation["reservationHash"] = json!(identity_hash(&reservation));
        if count == self.limits.transaction_items + 1 {
            let (previous, next, allocation) = &plans[0];
            let event = event_for(&reservation, allocation, "RESERVE")?;
            let mut guards = self
                .ledger
                .identity_guards(&input["reserveIdentityGuards"])?;
            // Guard inputs may target the ledger itself; the scoped ledger
            // validates/deduplicates them when creating its private witness.
            guards.push(self.ledger.absent_reservation(scope, id)?);
            let identity = self
                .ledger
                .claim_update(scope, previous, next, &event, guards)
                .await?;
            writes.splice(
                0..3,
                self.ledger
                    .update_with_identity(scope, previous, next, &event, &identity)?,
            );
        }
        if 1 + writes.len() + effects.len() > self.limits.transaction_items {
            return Err(Error::invalid(
                "Reservation exceeds atomic transaction limit",
            ));
        }
        let mut transaction = vec![self.ledger.prepare_reservation(scope, &reservation, true)?];
        transaction.extend(writes);
        transaction.extend(effects);
        match self.ledger.execute(transaction).await {
            Ok(()) => Ok(reservation),
            Err(error) if error.conflict => {
                let Some(saved) = self.get(scope, id).await? else {
                    return Err(error);
                };
                prove_request(&saved, &request_hash, &effects_hash)?;
                Ok(saved)
            }
            Err(error) => Err(error),
        }
    }
    pub async fn settle(&self, scope: &Value, id: &str, input: &Value) -> Result<Value> {
        let outcome = input["outcome"]
            .as_str()
            .filter(|v| ["COMMIT", "RELEASE"].contains(v))
            .ok_or_else(|| Error::invalid("Invalid reservation outcome"))?;
        let writes = self.ledger.effects(input.get("additionalWrites"))?;
        let reservation = self
            .get(scope, id)
            .await?
            .ok_or_else(|| Error::invalid("Unknown credit reservation"))?;
        let reserved = number(&reservation, "quantity")?;
        let used = input
            .get("quantityUsed")
            .filter(|v| !v.is_null())
            .map(safe)
            .unwrap_or_else(|| Some(if outcome == "COMMIT" { reserved } else { 0 }));
        let used = used
            .filter(|n| {
                *n <= reserved
                    && (outcome != "RELEASE" || *n == 0)
                    && (outcome != "COMMIT" || *n > 0)
            })
            .ok_or_else(|| Error::invalid("Invalid consumed reservation quantity"))?;
        let partial = used > 0 && used < reserved;
        let events = input
            .get("usageEvents")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(json!([]));
        let events = events
            .as_array()
            .filter(|a| a.len() <= self.limits.usage_events)
            .ok_or_else(|| Error::invalid("Invalid measured byte usage events"))?;
        let mut ids = std::collections::HashSet::new();
        if events.iter().any(|e| {
            !matches!(
                e["category"].as_str(),
                Some(
                    "STORAGE_BYTES_OBSERVED"
                        | "STORAGE_BYTES_ADJUSTMENT"
                        | "DELIVERY_BYTES_OBSERVED"
                )
            ) || (e["category"] != "STORAGE_BYTES_ADJUSTMENT"
                && e["quantity"].as_f64().is_some_and(|n| n < 0.))
                || !ids.insert(e["idempotencyKey"].clone())
        }) {
            return Err(Error::invalid("Invalid measured byte usage events"));
        }
        let mut usage_writes = Vec::new();
        for event in events {
            usage_writes.extend(self.ledger.prepare_usage(scope, event)?);
        }
        let mut effects = json!({"outcome":outcome,"writes":self.ledger.describe_effects(&writes)});
        if partial {
            effects["quantityUsed"] = json!(used);
        }
        if !events.is_empty() {
            effects["usageEvents"] = json!(events);
        }
        let effects_hash = hash(&effects);
        let state = if outcome == "COMMIT" {
            "COMMITTED"
        } else {
            "RELEASED"
        };
        if reservation["state"] != "RESERVED" {
            prove_settlement(&reservation, state, &effects_hash)?;
            return Ok(reservation);
        }
        let allocations = reservation["allocations"]
            .as_array()
            .ok_or_else(|| Error::invalid("Invalid durable reservation"))?;
        let count = writes.len()
            + usage_writes.len()
            + allocations.len() * 3
            + if partial { 2 } else { 0 }
            + 1;
        let identity_index = events.iter().position(|e| {
            e["category"] == "DELIVERY_BYTES_OBSERVED"
                && e["quantity"].as_f64().is_some_and(|n| n > 0.)
                && e["baseUnit"] == "BYTE"
                && e["sourceSystem"] == "managed-usage-quota"
                && e["referenceId"] == id
                && e["eventId"] == e["idempotencyKey"]
        });
        if count > self.limits.transaction_items
            && (count != self.limits.transaction_items + 1 || identity_index.is_none())
        {
            return Err(Error::invalid(
                "Settlement exceeds atomic transaction limit",
            ));
        }
        let mut settled = reservation.clone();
        extend(
            &mut settled,
            json!({"state":state,"settledAt":input["observedAt"],"effectsHash":effects_hash}),
        )?;
        if partial {
            settled["committedQuantity"] = json!(used);
        }
        if !events.is_empty() {
            settled["usageEvents"] = json!(events);
        }
        if input["observedAt"].as_str() < reservation["createdAt"].as_str() {
            return Err(Error::invalid("Settlement predates reservation"));
        }
        let mut transactions = vec![self.ledger.prepare_reservation(scope, &settled, false)?];
        transactions.extend(usage_writes);
        let mut remaining = used;
        for allocation in allocations {
            let lot = self
                .ledger
                .lot(
                    scope,
                    text(allocation, "lotId")?,
                    text(allocation, "grantIdentity")?,
                )
                .await?;
            let quantity = number(allocation, "quantity")?;
            let taken = remaining.min(quantity);
            let released = quantity - taken;
            remaining -= taken;
            let mut transitions = Vec::new();
            let mut next = lot.clone();
            if taken > 0 {
                next["reservedQuantity"] = json!(
                    number(&next, "reservedQuantity")?
                        .checked_sub(taken)
                        .ok_or_else(|| Error::invalid("Invalid processing credit lot"))?
                );
                next["remainingQuantity"] = json!(
                    number(&next, "remainingQuantity")?
                        .checked_sub(taken)
                        .ok_or_else(|| Error::invalid("Invalid processing credit lot"))?
                );
                next["spentQuantity"] = json!(number(&next, "spentQuantity")? + taken);
                let mut a = allocation.clone();
                a["quantity"] = json!(taken);
                transitions.push((next.clone(), event_for(&settled, &a, "COMMIT")?));
            }
            if released > 0 {
                next["reservedQuantity"] = json!(
                    number(&next, "reservedQuantity")?
                        .checked_sub(released)
                        .ok_or_else(|| Error::invalid("Invalid processing credit lot"))?
                );
                let mut a = allocation.clone();
                a["quantity"] = json!(released);
                transitions.push((next, event_for(&settled, &a, "RELEASE")?));
            }
            transactions.extend(self.ledger.prepare_transitions(scope, &lot, &transitions)?);
        }
        if transactions.len() + writes.len() > self.limits.transaction_items {
            let index = identity_index
                .filter(|_| transactions.len() + writes.len() == self.limits.transaction_items + 1)
                .ok_or_else(|| Error::invalid("Settlement exceeds atomic transaction limit"))?;
            let event = &events[index];
            let guard = self.ledger.reserved_reservation(
                scope,
                id,
                text(&reservation, "reservationHash")?,
            )?;
            let identity = self.ledger.claim_usage(scope, event, vec![guard]).await?;
            transactions.splice(
                1 + index * 2..1 + index * 2 + 2,
                self.ledger.usage_with_identity(scope, event, &identity)?,
            );
        }
        if transactions.len() + writes.len() > self.limits.transaction_items {
            return Err(Error::invalid(
                "Settlement exceeds atomic transaction limit",
            ));
        }
        transactions.extend(writes);
        match self.ledger.execute(transactions).await {
            Ok(()) => Ok(settled),
            Err(error) if error.conflict => {
                let Some(saved) = self.get(scope, id).await? else {
                    return Err(error);
                };
                if saved["state"] == "RESERVED" {
                    return Err(error);
                }
                prove_settlement(&saved, state, &effects_hash)?;
                Ok(saved)
            }
            Err(error) => Err(error),
        }
    }
}
fn prove_request(value: &Value, request: &str, effects: &str) -> Result<()> {
    if value["requestHash"] != request
        || !value
            .get("reserveEffectsHash")
            .map(|v| v.as_str() == Some(effects))
            .unwrap_or_else(|| hash(&json!([])) == effects)
    {
        return Err(Error::invalid("Reservation request conflicts"));
    }
    Ok(())
}
fn prove_settlement(value: &Value, state: &str, effects: &str) -> Result<()> {
    if value["state"] != state || value["effectsHash"] != effects {
        return Err(Error::invalid("Reservation settlement conflicts"));
    }
    Ok(())
}
pub fn identity_hash(value: &Value) -> String {
    let mut identity = json!({"requestHash":value["requestHash"],"createdAt":value["createdAt"],"allocations":value["allocations"]});
    for key in ["reserveEffectsHash", "reserveAttemptHash"] {
        if value[key].as_str().is_some_and(|s| !s.is_empty()) {
            identity[key] = value[key].clone();
        }
    }
    hash(&identity)
}
pub fn event_for(reservation: &Value, allocation: &Value, phase: &str) -> Result<Value> {
    let mut parts = vec![
        reservation["reservationId"].clone(),
        allocation["lotId"].clone(),
        json!(phase),
    ];
    if phase == "RESERVE"
        && reservation["reserveAttemptHash"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    {
        parts.push(reservation["reserveAttemptHash"].clone());
    }
    let id = format!("reservation:{}", hash(&json!(parts)));
    let at = if phase == "RESERVE" {
        &reservation["createdAt"]
    } else {
        &reservation["settledAt"]
    };
    let category = match phase {
        "RESERVE" => "PROCESSING_CREDITS_RESERVED",
        "COMMIT" => "PROCESSING_CREDITS_COMMITTED",
        "RELEASE" => "PROCESSING_CREDITS_RELEASED",
        _ => return Err(Error::invalid("Invalid reservation phase")),
    };
    let mut event = scope_of(reservation)?;
    extend(
        &mut event,
        json!({"eventId":id,"idempotencyKey":id,"category":category,"quantity":allocation["quantity"],"baseUnit":"CREDIT","observedAt":at,"periodKey":at.as_str().and_then(|s|s.get(..7)),"sourceSystem":"processing-reservations","lotId":allocation["lotId"],"referenceId":reservation["referenceId"]}),
    )?;
    Ok(event)
}
pub fn scope_of(value: &Value) -> Result<Value> {
    let mut scope = json!({});
    for key in ["product", "environment", "dataHomeRegion", "spaceId"] {
        scope[key] = value
            .get(key)
            .cloned()
            .ok_or_else(|| Error::invalid("Invalid billing scope"))?;
    }
    Ok(scope)
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| Error::invalid("Invalid durable reservation"))
}
fn safe(value: &Value) -> Option<u64> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0. && *n <= 9_007_199_254_740_991.)
        .map(|n| n as u64)
}
fn number(value: &Value, key: &str) -> Result<u64> {
    safe(&value[key]).ok_or_else(|| Error::invalid("Invalid processing credit lot"))
}
fn identifier(s: &str) -> bool {
    !s.trim_matches(js_space).is_empty() && s.encode_utf16().count() <= 200
}
fn js_space(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn extend(value: &mut Value, fields: Value) -> Result<()> {
    value
        .as_object_mut()
        .ok_or_else(|| Error::invalid("Invalid credit document"))?
        .extend(
            fields
                .as_object()
                .ok_or_else(|| Error::invalid("Invalid credit document"))?
                .clone(),
        );
    Ok(())
}
