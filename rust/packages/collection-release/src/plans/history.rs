//! Build delivery history from a plan and its immutable activity snapshots.
//! Hosts must independently authorize each read and bind it to the same cell.
//! A cursor locates a page. It grants no access to its deliveries.
use super::{PlanError, Result, identity, instant, invalid};
use crate::field;
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use ubeeq_runtime_contracts::identity::fingerprint;

pub const SIZE_ERROR: &str = "Choose a history page size between 1 and 100.";
pub const CURSOR_ERROR: &str = "This history cursor belongs to another announcement.";
const BAD_RECORD: PlanError = invalid("Invalid delivery history record.");

struct Scope<'a> {
    tenant: &'a str,
    creator: &'a str,
}

impl Scope<'_> {
    fn check(&self, row: &Value, current: bool) -> Result<()> {
        let agrees = |key: &str, expected: &str| match row.get(key) {
            Some(id) => id == expected,
            None => !current,
        };
        if !agrees("tenantId", self.tenant)
            || !agrees("creatorIdentityId", self.creator)
            || row.get("creatorId").is_some_and(|id| id != self.creator)
        {
            return Err(BAD_RECORD);
        }
        Ok(())
    }
}

/// Records are observed in source order. A historical observation can
/// replace the sort time of an earlier entry for the same delivery.
pub struct History<'a> {
    scope: Scope<'a>,
    binding: String,
    size: usize,
    after: Option<String>,
    entries: BTreeMap<String, String>,
}

fn decode(cursor: &str, binding: &str) -> Option<String> {
    if cursor.len() > 4096 {
        return None;
    }
    let token = cursor.replace('+', "-").replace('/', "_");
    let bytes = URL_SAFE_NO_PAD
        .decode(&token)
        .or_else(|_| URL_SAFE.decode(token))
        .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    if value["fingerprint"] != binding {
        return None;
    }
    Some(value["after"].as_str()?.to_owned())
}

impl<'a> History<'a> {
    /// Bind the cursor to the trusted tenant, Creator, plan, page size
    /// and contract version. The default page size is 50.
    pub fn new(
        tenant: &'a str,
        creator: &'a str,
        plan: &str,
        limit: Option<usize>,
        cursor: Option<&str>,
    ) -> Result<Self> {
        for id in [tenant, creator, plan] {
            identity(id).map_err(|_| BAD_RECORD)?;
        }
        let size = limit.unwrap_or(50);
        if !(1..=100).contains(&size) {
            return Err(invalid(SIZE_ERROR));
        }
        let binding = fingerprint(&json!([{"tenantId":tenant,"creatorId":creator},plan,size,1]));
        let after = cursor
            .filter(|s| !s.is_empty())
            .map(|s| decode(s, &binding).ok_or(invalid(CURSOR_ERROR)))
            .transpose()?
            .filter(|s| !s.is_empty());
        Ok(Self {
            scope: Scope { tenant, creator },
            binding,
            size,
            after,
            entries: BTreeMap::new(),
        })
    }

    /// Observe a current delivery or the identity in a verified snapshot.
    /// Only the ID and time are retained. Supply live steps before snapshots.
    pub fn observe(&mut self, record: &Value) -> Result<()> {
        self.scope.check(record, false)?;
        let id = field(record, "communityDeliveryId").map_err(|_| BAD_RECORD)?;
        let at = record["createdAt"]
            .as_str()
            .filter(|v| instant(v).is_some())
            .ok_or(BAD_RECORD)?;
        self.entries.insert(id.to_owned(), format!("{at}:{id}"));
        Ok(())
    }

    /// Select before fetching live details. Missing deliveries occupy a
    /// position in the sequence even when they no longer have a public URL.
    pub fn page(self) -> Page<'a> {
        let total = self.entries.len();
        let mut order = self
            .entries
            .into_iter()
            .filter(|(_, key)| {
                self.after
                    .as_ref()
                    .is_none_or(|after| key.encode_utf16().cmp(after.encode_utf16()).is_lt())
            })
            .collect::<Vec<_>>();
        // Match the original UTF-16 string comparison, including ties on time.
        order.sort_by(|a, b| b.1.encode_utf16().cmp(a.1.encode_utf16()));
        let next = (order.len() > self.size).then(|| {
            // Field order and the unpadded alphabet are part of the wire format.
            URL_SAFE_NO_PAD.encode(format!(
                r#"{{"fingerprint":"{}","after":{}}}"#,
                self.binding,
                json!(order[self.size - 1].1)
            ))
        });
        let ids = order
            .into_iter()
            .take(self.size)
            .map(|(id, _)| id)
            .collect();
        Page {
            scope: self.scope,
            ids,
            total,
            next,
        }
    }
}

/// A window of unique delivery IDs in descending history order.
pub struct Page<'a> {
    scope: Scope<'a>,
    ids: Vec<String>,
    total: usize,
    next: Option<String>,
}

impl Page<'_> {
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Supply one scoped, fresh read per selected ID in order. Use None
    /// only for confirmed absence. Propagate storage failures to the caller.
    pub fn render(&self, current: &[Option<Value>]) -> Result<Value> {
        if current.len() != self.ids.len() {
            return Err(BAD_RECORD);
        }
        let mut items = Vec::new();
        for (id, entry) in self.ids.iter().zip(current) {
            let Some(value) = entry else { continue };
            if value["communityDeliveryId"] != id.as_str() {
                return Err(BAD_RECORD);
            }
            self.scope.check(value, true)?;
            items.push(project(value)?);
        }
        let mut response = json!({"items":items,"total":self.total});
        if let Some(cursor) = &self.next {
            response["nextCursor"] = json!(cursor);
        }
        Ok(response)
    }
}

fn project(value: &Value) -> Result<Value> {
    let mut out = json!({});
    for (source, keys) in [
        (
            value,
            "communityDeliveryId communityDestinationId provider status createdAt sentAt errorCode errorMessage deliveryResultKind",
        ),
        (&value["orchestration"], "generation contentRevision dueAt"),
    ] {
        for key in keys.split_ascii_whitespace() {
            if let Some(v) = source.get(key) {
                if !v.is_null()
                    && !v.is_string()
                    && !(matches!(key, "generation" | "contentRevision") && v.is_number())
                {
                    return Err(BAD_RECORD);
                }
                out[key] = v.clone();
            }
        }
    }
    if let Some(url) = value["remoteUrl"]
        .as_str()
        .filter(|s| ubeeq_announcement_templates::durable_url(s))
    {
        out["remoteUrl"] = json!(url);
    }
    Ok(out)
}
