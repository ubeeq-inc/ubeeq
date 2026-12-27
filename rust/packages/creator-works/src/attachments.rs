//! Pure attachment changes. The host supplies a complete scoped list of
//! joined assets and links and verifies storage before committing the plan.
use super::{Error, HashSet, Inventory, Result, Value, json, text};

const MAX: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy)]
pub struct Replacement<'a> {
    pub asset_id: &'a str,
    pub revision: u64,
    pub checksum: &'a str,
}

/// The previous asset remains intact. Save the superseded link (if any),
/// the new asset, its link and the Work revision together under conditions.
#[derive(Debug, PartialEq)]
pub struct Attachment {
    pub previous_revision: u64,
    pub work: Value,
    pub asset: Value,
    pub link: Value,
    pub superseded: Option<Value>,
}

fn integer(v: &Value) -> Result<u64> {
    v.as_u64().filter(|n| *n <= MAX).ok_or(Error::InvalidRecord)
}

impl Inventory<'_> {
    /// Append at max(position)+1, or reuse the exact reviewed position.
    /// A replacement requires current authority to replace this specific
    /// asset, in addition to the general scope used to open the inventory.
    pub fn attach(
        &self,
        work_id: &str,
        current: &[Value],
        asset: &Value,
        replace: Option<Replacement<'_>>,
        now: &str,
        stored: impl FnOnce(&Value) -> bool,
    ) -> Result<Attachment> {
        let before = self.get(work_id)?;
        if before["status"] == "deleted" || !before["deletedAt"].is_null() {
            return Err(Error::Missing);
        }
        let rev = integer(&before["revision"])?;
        let fresh = text(&asset["assetId"])?;
        let scoped =
            |a: &Value| a["tenantId"] == self.scope.tenant && a["creatorId"] == self.scope.creator;
        if rev == 0
            || rev == MAX
            || now.is_empty()
            || !scoped(asset)
            || !asset["deletedAt"].is_null()
            || !asset["replacedByAssetId"].is_null()
            || asset.get("attachment").is_some()
            || !stored(asset)
        {
            return Err(Error::InvalidRecord);
        }
        let primary = match &before["primaryAssetId"] {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            id => Some(text(id)?),
        };
        let mut ids = HashSet::new();
        let mut last = None;
        let mut prior = None;
        for row in current {
            let id = text(&row["assetId"])?;
            let link = &row["attachment"];
            if !scoped(row)
                || !ids.insert(id)
                || link["assetId"] != id
                || link["workId"] != work_id
                || link.get("tenantId").is_some_and(|t| t != self.scope.tenant)
                || link
                    .get("creatorId")
                    .is_some_and(|o| o != self.scope.creator)
            {
                return Err(Error::InvalidRecord);
            }
            if id == fresh {
                return Err(Error::RevisionConflict);
            }
            let pos = integer(&link["position"])?;
            last = Some(pos.max(last.unwrap_or(0)));
            if replace.is_some_and(|r| r.asset_id == id) {
                prior = Some(row);
            }
        }
        let (link, superseded, promote) = if let Some(r) = replace {
            let previous = prior.ok_or(Error::RevisionConflict)?;
            let retained = &previous["attachment"];
            if r.revision != rev
                || r.checksum.is_empty()
                || previous["checksumSha256"] != r.checksum
                || before["status"] == "archived"
                || !before["archivedAt"].is_null()
                || previous["status"] != "ready"
                || !previous["deletedAt"].is_null()
                || !previous["replacedByAssetId"].is_null()
                || !retained["replacedByAssetId"].is_null()
                || text(&previous["kind"])? != asset["kind"]
                || asset["status"] != "ready"
            {
                return Err(Error::RevisionConflict);
            }
            let promote = primary == Some(r.asset_id)
                || (primary.is_none()
                    && (retained["role"] == "primary" || retained["position"] == 0));
            let mut old = retained.clone();
            old["replacedByAssetId"] = json!(fresh);
            let mut next = retained.clone();
            next["assetId"] = json!(fresh);
            (next, Some(old), promote)
        } else {
            let position = match last {
                None => 0,
                Some(MAX) => return Err(Error::InvalidRecord),
                Some(n) => n + 1,
            };
            let role = if primary.is_none() {
                "primary"
            } else {
                "content"
            };
            (
                json!({"workId":work_id,"assetId":fresh,"position":position,"role":role}),
                None,
                primary.is_none(),
            )
        };
        let mut work = before.clone();
        if promote {
            work["primaryAssetId"] = json!(fresh);
        }
        work["revision"] = json!(rev + 1);
        work["updatedAt"] = json!(now);
        Ok(Attachment {
            previous_revision: rev,
            work,
            asset: asset.clone(),
            link,
            superseded,
        })
    }
}
