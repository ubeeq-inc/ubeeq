//! Work publication selection. Callers supply the publications of a
//! single Work and the current policy outcome in the same authority scope.
use crate::Eligibility;
use serde_json::Value;

/// The canonical "native" destination is always recognized. Additional
/// aliases come from deployment configuration, never from the request.
#[derive(Default)]
pub struct Native<'a> {
    pub aliases: &'a [String],
}
fn visible(row: &Value) -> bool {
    match row.get("visibility") {
        None | Some(Value::Null) => true,
        Some(v) => matches!(v.as_str(), Some("" | "public" | "unlisted")),
    }
}
impl Native<'_> {
    pub fn recognizes(&self, destination: &str) -> bool {
        destination == "native"
            || !destination.is_empty() && self.aliases.iter().any(|s| s == destination)
    }

    /// Inventory only. Live private publications remain in this iterator.
    pub fn live<'a>(&'a self, rows: &'a [Value]) -> impl Iterator<Item = &'a Value> {
        rows.iter().filter(|p| {
            p["status"] == "live"
                && p["destination"]
                    .as_str()
                    .is_some_and(|s| self.recognizes(s))
        })
    }
    /// Prefer the first visible canonical publication, then the first
    /// visible alias. Resolve audience and ownership before serving a row.
    pub fn resolve<'a>(&'a self, rows: &'a [Value]) -> Option<&'a Value> {
        self.live(rows)
            .filter(|p| visible(p))
            .min_by_key(|p| p["destination"] != "native")
    }

    pub fn eligibility(
        &self,
        work_id: &str,
        creator_id: &str,
        status: &str,
        destination: &str,
        rows: &[Value],
        policy_allowed: bool,
    ) -> Eligibility {
        let reason = if work_id.is_empty()
            || creator_id.is_empty()
            || matches!(status, "archived" | "deleted")
        {
            Some("Work is unavailable for this Creator.")
        } else if !self.recognizes(destination) {
            Some("Release must be validated on this native destination.")
        } else if !policy_allowed {
            Some("Destination policy or an active rights/safety hold excludes this Work.")
        } else if !self.live(rows).any(|p| {
            p["creatorId"] == creator_id
                && p.get("workId").is_none_or(|id| id == work_id)
                && visible(p)
                && match &p["providerData"]["nativeDestination"] {
                    Value::Null => true,
                    Value::String(s) => s.is_empty() || self.recognizes(s),
                    _ => false,
                }
        }) {
            Some("No released native Work Publication is available. Publish the Work separately.")
        } else {
            None
        };
        Eligibility {
            work_id: work_id.to_owned(),
            allowed: reason.is_none(),
            reason: reason.map(str::to_owned),
        }
    }
}
