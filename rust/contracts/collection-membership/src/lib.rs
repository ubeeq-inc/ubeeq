use serde_json::{Value, json};
use std::{collections::HashSet, future::Future};
pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
fn js_whitespace(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
pub fn identifier(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty() && s.encode_utf16().count() <= 512 && s.trim_matches(js_whitespace) == s
    })
}
pub fn revision(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n.is_finite() && n >= 0.0 && n <= MAX_SAFE_INTEGER as f64 && n.fract() == 0.0)
        .then_some(n as u64)
}
fn identifiers(value: &Value) -> bool {
    value.as_array().is_some_and(|ids| {
        ids.len() <= 10000
            && ids.iter().all(identifier)
            && ids
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>()
                .len()
                == ids.len()
    })
}
/// Host-owned durable boundary. Recheck current scope/permission in the atomic
/// commit and persist original-intent idempotency plus audit evidence together.
/// Only an explicit conflict may be retried. Ambiguous errors must propagate.
pub trait CollectionMembershipPort {
    fn authorize(&mut self, target: Value) -> impl Future<Output = Result<(), String>> + Send;
    fn read(&mut self, target: Value) -> impl Future<Output = Result<Value, String>> + Send;
    fn compare_and_swap(
        &mut self,
        commit: Value,
    ) -> impl Future<Output = Result<Value, String>> + Send;
}
pub async fn add_scoped_collection_members<P: CollectionMembershipPort + Send>(
    port: &mut P,
    input: Value,
) -> Result<Value, String> {
    if ![
        &input["scope"]["tenantId"],
        &input["scope"]["creatorId"],
        &input["scope"]["cellId"],
        &input["actorId"],
        &input["collectionId"],
        &input["operationId"],
    ]
    .into_iter()
    .all(identifier)
        || !identifiers(&input["addMemberIds"])
    {
        return Err("Invalid scoped collection membership operation.".into());
    }
    let target = json!({"scope":input["scope"],"actorId":input["actorId"],"collectionId":input["collectionId"]});
    for _ in 0..3 {
        port.authorize(target.clone()).await?;
        let snapshot = port.read(target.clone()).await?;
        let previous = revision(&snapshot["revision"]).filter(|n| *n < MAX_SAFE_INTEGER);
        if previous.is_none() || !identifiers(&snapshot["memberIds"]) {
            return Err("Invalid collection membership snapshot.".into());
        }
        let previous = previous.unwrap();
        let mut members = snapshot["memberIds"].as_array().unwrap().clone();
        let mut changed = false;
        for id in input["addMemberIds"].as_array().unwrap() {
            if !members.contains(id) {
                members.push(id.clone());
                changed = true;
            }
        }
        if members.len() > 10000 {
            return Err("Collection membership limit exceeded.".into());
        }
        let mut commit = target.clone();
        commit["operationId"] = input["operationId"].clone();
        commit["expectedRevision"] = json!(previous);
        commit["addMemberIds"] = input["addMemberIds"].clone();
        commit["memberIds"] = json!(members);
        let receipt = port.compare_and_swap(commit).await?;
        if receipt["status"] == "conflict" {
            continue;
        }
        let observed = revision(&receipt["revision"]);
        if !matches!(receipt["status"].as_str(), Some("committed" | "replayed"))
            || observed.is_none()
            || receipt["status"] == "committed" && observed != Some(previous + 1)
        {
            return Err("Invalid collection membership receipt.".into());
        }
        return Ok(
            json!({"revision":observed.unwrap(),"changed":receipt["status"]=="committed"&&changed}),
        );
    }
    Err("Collection membership changed repeatedly; reload and retry.".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn javascript_identifier_and_integer_boundaries() {
        assert!(!identifier(&json!("\u{feff}actor")));
        assert!(identifier(&json!("\u{0085}actor")));
        assert!(!identifier(&json!("😀".repeat(257))));
        assert_eq!(revision(&json!(1.0)), Some(1));
        assert_eq!(revision(&json!(MAX_SAFE_INTEGER + 1)), None);
    }
}
