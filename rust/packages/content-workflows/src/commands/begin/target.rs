use super::*;
use std::collections::BTreeSet;

/// Resolve these with the host's authorized, ordered membership and
/// component readers. Never deserialize one of these from a request.
pub enum Subject<'a> {
    Missing,
    Work(Work<'a>),
    Collection(Collection<'a>),
}
pub struct Work<'a> {
    pub profile: &'a Value,
    pub assets: &'a [Value],
    pub discovery_opted_in: bool,
}
pub struct Collection<'a> {
    pub profile: &'a Value,
    /// Ordered direct membership is the starting point for edits.
    pub ordered_ids: &'a [String],
    /// Effective member Work profiles, including nested memberships.
    pub members: &'a [Value],
    /// The creator's scoped collection list in its original order.
    pub catalogue: &'a [Value],
    pub initial: Option<&'a str>,
}
fn missing_subject() -> Error {
    Error {
        status: 404,
        code: "not_found",
        message: "Choose available content owned by this Creator Identity.",
    }
}
fn id<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or_else(damaged)
}
fn scoped(scope: Scope<'_>, row: &Value) -> bool {
    row["tenantId"] == scope.tenant && row["creatorId"] == scope.creator
}
fn text(v: &Value) -> Result<&str> {
    if v.is_null() {
        Ok("")
    } else {
        v.as_str().ok_or_else(damaged)
    }
}
fn member_revision(v: &Value) -> Result<u64> {
    if v.is_null() {
        Ok(0)
    } else {
        v.as_u64()
            .filter(|r| *r <= MAX_REVISION)
            .ok_or_else(damaged)
    }
}

impl Subject<'_> {
    pub(super) fn hydrate(
        &self,
        scope: Scope<'_>,
        unit: &Unit,
        row: &mut Value,
        creator_initial: Option<&str>,
    ) -> Result<()> {
        let (profile, initial) = match (self, unit) {
            (Self::Missing, _) => return Err(missing_subject()),
            (Self::Work(input), Unit::Work(_)) => (input.profile, creator_initial),
            (Self::Collection(input), Unit::Collection(_)) => (
                input.profile,
                input.initial.filter(|s| !s.is_empty()).or(creator_initial),
            ),
            _ => return Err(damaged()),
        };
        let current = references::profile_revision(profile, scope, unit)?;
        let mut target = row["entry"]["target"].clone();
        if target["revision"].as_f64() != Some(current as f64) {
            return Err(conflict("The content changed. Refresh its preparation."));
        }
        target["revision"] = json!(current);
        row["entry"]["target"] = target.clone();
        row["arrangement"] = target["kind"].clone();
        row["title"] = json!(text(&profile["title"])?);
        row["units"] = json!([target]);
        row["changes"] = json!({"id":format!("changes-{}",id(row,"id")?),"target":target,"additions":[],"replacements":[],"state":"applied"});
        if initial == Some("off") {
            row["settings"]["announce"]["mode"] = json!("off")
        }
        match self {
            Self::Work(work) => work.hydrate(scope, row),
            Self::Collection(collection) => collection.hydrate(scope, row),
            Self::Missing => Err(missing_subject()),
        }
    }
}

impl Work<'_> {
    fn hydrate(&self, scope: Scope<'_>, row: &mut Value) -> Result<()> {
        row["settings"]["discovery"] = json!(self.discovery_opted_in);
        let changes = &mut row["changes"];
        let mut ordered = Vec::new();
        let mut metadata = json!({});
        for asset in self.assets {
            let key = id(asset, "assetId")?;
            let link = &asset["attachment"];
            if !link.is_object() || metadata.get(key).is_some() {
                return Err(damaged());
            }
            for source in [asset, link] {
                if source.get("tenantId").is_some_and(|t| t != scope.tenant)
                    || source.get("creatorId").is_some_and(|c| c != scope.creator)
                    || source
                        .get("workId")
                        .is_some_and(|w| *w != self.profile["workId"])
                    || source.get("assetId").is_some_and(|a| a != key)
                {
                    return Err(damaged());
                }
            }
            ordered.push(key);
            metadata[key] =
                json!({"caption":text(&link["caption"])?,"altText":text(&link["altText"])?});
        }
        changes["orderedIds"] = json!(ordered);
        changes["componentMetadata"] = metadata;
        if let Some(primary) = self.profile.get("primaryAssetId") {
            if primary.as_str().is_none_or(|v| !valid_id(v)) {
                return Err(damaged());
            }
            changes["primaryId"] = primary.clone();
        }
        Ok(())
    }
}
impl Collection<'_> {
    fn hydrate(&self, scope: Scope<'_>, row: &mut Value) -> Result<()> {
        let ty = self.profile["type"].as_str().ok_or_else(damaged)?;
        row["collectionType"] = json!(ty);
        row["settings"]["structure"] =
            json!({"collectionType":ty,"order":"intake","cover":"first_eligible_image"});
        if self.ordered_ids.iter().any(|s| !valid_id(s)) {
            return Err(damaged());
        }
        row["changes"]["orderedIds"] = json!(self.ordered_ids);
        let units = row["units"].as_array_mut().ok_or_else(damaged)?;
        for work in self.members {
            if !scoped(scope, work) {
                return Err(damaged());
            }
            units.push(json!({"kind":"work","id":id(work,"workId")?,"revision":member_revision(&work["revision"])?}));
        }
        let mut seen = BTreeSet::new();
        let mut children = Vec::new();
        for child in self.catalogue {
            let key = id(child, "collectionId")?;
            if !scoped(scope, child) || !seen.insert(key) {
                return Err(damaged());
            }
            if let Some(volumes) = child.get("volumeIds") {
                let ids = volumes.as_array().ok_or_else(damaged)?;
                if ids.contains(&self.profile["collectionId"]) {
                    children.push(json!({"kind":"collection","id":key,"revision":member_revision(&child["revision"])?}));
                }
            }
        }
        row["hierarchy"] = json!({"children":children,"state":"applied"});
        Ok(())
    }
}
