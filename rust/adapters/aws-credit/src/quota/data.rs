use super::*;
use time::{Date, Month};
pub(super) const MAX: i128 = 9_007_199_254_740_991;
pub(super) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
pub(super) fn truthy_field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| truthy(v))
}
pub(super) fn identifier(v: &Value) -> bool {
    v.as_str().is_some_and(id)
}
pub(super) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c|matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}
pub(super) fn id(s: &str) -> bool {
    !js_trim(s).is_empty() && s.encode_utf16().count() <= 200
}
pub(super) fn integer(v: &Value, signed: bool) -> Result<i128> {
    let n = if v.is_null() {
        0.
    } else {
        v.as_f64()
            .ok_or_else(|| Error::invalid("Invalid managed usage quantity"))?
    };
    if !n.is_finite() || n.fract() != 0. || n.abs() > MAX as f64 || (!signed && n < 0.) {
        return Err(Error::invalid("Invalid managed usage quantity"));
    }
    Ok(n as i128)
}
pub(super) fn required(v: &Value, signed: bool) -> Result<i128> {
    if !v.is_number() {
        return Err(Error::invalid("Missing managed usage quantity"));
    }
    integer(v, signed)
}
pub(super) fn sum(n: i128) -> Result<Value> {
    if !(0..=MAX).contains(&n) {
        return Err(Error::invalid("Invalid managed usage quantity"));
    }
    Ok(json!(n))
}
pub(super) fn count(v: &Value, k: &str) -> Result<i128> {
    required(&v[k], false)
}
pub(super) fn hex(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
pub(super) fn instant(v: &Value) -> bool {
    instant_millis(v).is_some()
}
fn instant_millis(v: &Value) -> Option<i128> {
    let s = v.as_str()?;
    let (year, p) = match s.len() {
        24 => (s.get(..4)?.parse::<i32>().ok()?, 4),
        27 => {
            let sign = s.as_bytes()[0];
            if sign != b'+' && sign != b'-' {
                return None;
            }
            let y = s.get(1..7)?.parse::<i32>().ok()?;
            if (sign == b'+' && y < 10000) || (sign == b'-' && y == 0) {
                return None;
            }
            ((if sign == b'-' { -1 } else { 1 }) * y, 7)
        }
        _ => return None,
    };
    let punctuation = [
        (p, b'-'),
        (p + 3, b'-'),
        (p + 6, b'T'),
        (p + 9, b':'),
        (p + 12, b':'),
        (p + 15, b'.'),
        (p + 19, b'Z'),
    ];
    let b = s.as_bytes();
    if punctuation.iter().any(|(i, c)| b[*i] != *c)
        || b.iter().enumerate().any(|(i, c)| {
            !punctuation.iter().any(|(j, _)| i == *j) && !(p == 7 && i == 0) && !c.is_ascii_digit()
        })
    {
        return None;
    }
    let n = |a, z| s.get(a..z)?.parse::<u8>().ok();
    let t = Date::from_calendar_date(
        year,
        Month::try_from(n(p + 1, p + 3)?).ok()?,
        n(p + 4, p + 6)?,
    )
    .ok()?
    .with_hms_milli(
        n(p + 7, p + 9)?,
        n(p + 10, p + 12)?,
        n(p + 13, p + 15)?,
        s.get(p + 16..p + 19)?.parse().ok()?,
    )
    .ok()?
    .assume_utc();
    let millis = t.unix_timestamp_nanos() / 1_000_000;
    (millis.abs() <= 8_640_000_000_000_000).then_some(millis)
}
pub(super) fn valid_period(v: &Value) -> bool {
    v.is_object()
        && identifier(&v["key"])
        && instant(&v["start"])
        && instant(&v["end"])
        && v["start"].as_str() < v["end"].as_str()
}
pub(super) fn contains(p: &Value, at: &Value) -> bool {
    p["start"].as_str() <= at.as_str() && at.as_str() < p["end"].as_str()
}
pub(super) fn same(a: &Value, b: &Value) -> bool {
    hash(a) == hash(b)
}
pub(super) fn pinned(c: Option<&Value>) -> bool {
    c.is_some_and(|c| matches!(c["state"].as_str(), Some("PINNED" | "FINALIZED")))
}
pub(super) fn retry(e: &Error) -> bool {
    // Quota restarts the full observation under the original SDK classes.
    // Read failures retain conflict=false and cannot mint accepting evidence.
    e.conflict
        || e.service_code.as_deref().is_some_and(|c| {
            matches!(
                c,
                "TransactionCanceledException"
                    | "ConditionalCheckFailedException"
                    | "TransactionConflictException"
            )
        })
}
pub(super) fn set(mut v: Value, fields: Value) -> Value {
    v.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    v
}
pub(super) fn request_hash(creator: &str, key: &str, operation: &Value, amounts: &Value) -> String {
    hash(&json!({"creatorId":creator,"key":key,"operation":operation,"amounts":amounts}))
}
pub(super) fn settlement_hash(operation: &Value, amounts: &Value, at: Option<&Value>) -> String {
    let mut v = amounts
        .as_object()
        .cloned()
        .map(Value::Object)
        .unwrap_or_else(|| json!({}));
    v["operation"] = operation.clone();
    if let Some(at) = at {
        v["observedAt"] = at.clone();
    }
    hash(&v)
}
pub(super) fn amounts(input: &Value, settle: bool) -> Result<Value> {
    Ok(
        json!({"credits":integer(&input[if settle{"processingCreditsUsed"}else{"processingCreditsDelta"}],false)?,"storage":integer(&input["storageBytesDelta"],settle)?,"delivery":integer(&input["deliveryBytesDelta"],false)?}),
    )
}
pub(super) fn events(receipt: &Value, amounts: &Value, at: &Value) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for kind in ["storage", "delivery"] {
        let quantity = required(&amounts[kind], kind == "storage")?;
        if quantity == 0 {
            continue;
        }
        let id = format!(
            "quota:{}",
            hash(&json!([receipt["creditReservationId"], kind]))
        );
        let mut event = receipt["scope"].clone();
        event = set(
            event,
            json!({"eventId":id,"idempotencyKey":id,"category":if kind=="delivery"{"DELIVERY_BYTES_OBSERVED"}else if quantity<0{"STORAGE_BYTES_ADJUSTMENT"}else{"STORAGE_BYTES_OBSERVED"},"quantity":quantity,"baseUnit":"BYTE","observedAt":at,"periodKey":at.as_str().and_then(|s|s.get(..7)),"sourceSystem":"managed-usage-quota","referenceId":receipt["creditReservationId"]}),
        );
        result.push(event);
    }
    Ok(result)
}
pub(super) fn allowed(key: &str) -> Value {
    json!({"allowed":true,"reservationId":key})
}
pub(super) fn denied(reason: impl AsRef<str>) -> Value {
    json!({"allowed":false,"reasonCode":reason.as_ref()})
}
pub(super) fn prove_request(r: &Value, h: &str, key: &str) -> Result<Value> {
    if r["requestHash"] != h {
        return Err(Error::invalid("Quota idempotency conflict"));
    }
    Ok(if r["state"] == "CLOSED" {
        denied("RESERVATION_CLOSED")
    } else {
        allowed(key)
    })
}
pub(super) fn prove_settlement(r: &Value, h: &str) -> Result<()> {
    if r["state"] != "SETTLED" || r["settlement"]["hash"] != h {
        return Err(Error::invalid("Quota settlement idempotency conflict"));
    }
    Ok(())
}
