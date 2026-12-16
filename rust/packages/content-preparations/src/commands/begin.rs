//! Open the draft from current scoped data. Input from the caller describes
//! intent only. The host supplies identity, prior state and resolved members.
use super::{
    Editor, Error, Record, Result, Value, bound_target, conflict, identifier, invalid, json, list,
    manager, revision, scoped, text, validation,
};

/// Inputs for the specific reference read by the current transaction.
/// Prior drafts must include every completed match. Collection members include
/// resolved descendants; direct members supply the editable ordering.
#[derive(Default)]
pub struct Context {
    pub prior: Vec<Value>,
    pub creator_preference: Value,
    pub unit_preference: Value,
    pub discovery: Value,
    pub resolved: Vec<String>,
    pub direct: Vec<String>,
    pub collections: Vec<Value>,
}

fn inherit(view: &impl Editor, d: &mut Value, r: &Value, c: &Context) -> Result<()> {
    let mut last: Option<&Value> = None;
    for row in c.prior.iter().filter(|row| row["state"] == "completed") {
        if list(&row["units"])?
            .iter()
            .any(|u| u["kind"] == r["kind"] && u["id"] == r["id"])
            && last.is_none_or(|old| row["updatedAt"].as_str() > old["updatedAt"].as_str())
        {
            text(&row["updatedAt"])?;
            last = Some(row);
        }
    }
    if let Some(old) = last {
        if !scoped(view, old) {
            return Err(super::missing());
        }
        d["settings"] = old["settings"].clone();
        d["settings"]
            .as_object_mut()
            .ok_or(Error::InvalidInput)?
            .remove("releaseTime");
        if let Some(preset) = old.get("preset").filter(|p| p.is_object()) {
            d["preset"] = preset.clone();
        }
        d["previews"] = Value::Array(list(&old["previews"])?.to_vec());
    }
    validation::draft(d)?;
    let custom = (r["kind"] == "collection")
        .then(|| c.unit_preference["value"]["patch"]["initial"]["behaviour"].as_str())
        .flatten()
        .filter(|s| !s.is_empty());
    if custom.or_else(|| c.creator_preference["value"]["settings"]["initial"]["behaviour"].as_str())
        == Some("off")
    {
        d["settings"]["announce"]["mode"] = json!("off");
    }
    Ok(())
}

fn collection(
    view: &impl Editor,
    d: &mut Value,
    r: &Value,
    row: &Value,
    c: &Context,
) -> Result<()> {
    let mut units = vec![r.clone()];
    for id in &c.resolved {
        if let Some(work) = view.read(Record::Work, identifier(id)?)?
            && scoped(view, &work)
        {
            if work["workId"] != *id {
                return Err(conflict());
            }
            units.push(json!({"kind":"work","id":id,"revision":revision(&work["revision"])?}));
        }
    }
    for id in &c.direct {
        identifier(id)?;
    }
    d["units"] = Value::Array(units);
    d["changes"]["orderedIds"] = json!(c.direct);
    d["collectionType"] = row["type"].clone();
    d["settings"]["structure"] =
        json!({"collectionType":row["type"],"order":"intake","cover":"first_eligible_image"});
    let mut children = vec![];
    for child in &c.collections {
        if scoped(view, child)
            && child["volumeIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&r["id"]))
        {
            let id = identifier(text(&child["collectionId"])?)?;
            let rev = revision(child.get("revision").unwrap_or(&Value::from(0)))?;
            children.push(json!({"kind":"collection","id":id,"revision":rev}));
        }
    }
    d["hierarchy"] = json!({"children":children,"state":"applied"});
    Ok(())
}

fn work(view: &impl Editor, d: &mut Value, r: &Value, row: &Value, c: &Context) -> Result<()> {
    d["units"] = json!([r]);
    d["settings"]["discovery"] = json!(c.discovery["state"] == "opted_in");
    if let Some(primary) = row.get("primaryAssetId") {
        d["changes"]["primaryId"] = primary.clone();
    }
    let (order, metadata) = components(view, text(&r["id"])?)?;
    d["changes"]["orderedIds"] = json!(order);
    d["changes"]["componentMetadata"] = metadata;
    Ok(())
}

pub(super) fn checked_components(view: &impl Editor, work_id: &str) -> Result<Vec<Value>> {
    let items = view.components(work_id)?;
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        let id = text(&item["assetId"])?;
        if !scoped(view, item)
            || item["attachment"]["workId"] != work_id
            || item["attachment"]["assetId"] != id
            || !item["deletedAt"].is_null()
            || !seen.insert(id)
        {
            return Err(conflict());
        }
    }
    Ok(items)
}

pub(super) fn components(view: &impl Editor, work_id: &str) -> Result<(Vec<String>, Value)> {
    let mut order = vec![];
    let mut components = json!({});
    for item in checked_components(view, work_id)? {
        let id = text(&item["assetId"])?;
        order.push(id.to_owned());
        let fields = &item["attachment"];
        components[id] = json!({"caption":fields["caption"].as_str().unwrap_or_default(),"altText":fields["altText"].as_str().unwrap_or_default()});
    }
    Ok((order, components))
}

pub(super) fn check_entry(entry: &Value) -> Result<&str> {
    let bad = || invalid("Choose a valid content entry context.");
    let intent = entry["intent"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "new" | "work" | "collection" | "add" | "preview" | "announce"
            )
        })
        .ok_or_else(bad)?;
    if let Some(path) = entry.get("returnPath")
        && !path.as_str().is_some_and(|s| {
            s.starts_with("/studio/") && !s.contains('\\') && s.encode_utf16().count() <= 2000
        })
    {
        return Err(bad());
    }
    if matches!(intent, "add" | "preview" | "announce") && entry["target"].is_null() {
        return Err(invalid("Choose the content to prepare."));
    }
    Ok(intent)
}

pub(super) fn open(
    view: &impl Editor,
    id: &str,
    entry: &Value,
    op: &str,
    at: &str,
) -> Result<Value> {
    let intent = check_entry(entry)?;
    if intent == "collection" {
        manager(view, true)?;
    }
    if view.read(Record::Draft, identifier(id)?)?.is_some() {
        return Err(conflict());
    }
    let scope = view.scope();
    let mut d = json!({"id":id,"schemaVersion":1,"tenantId":scope.tenant,"creatorId":scope.creator,"actorId":view.actor(),
        "revision":1,"createdAt":at,"updatedAt":at,"entry":entry,"checkpoint":if intent=="announce"{"announce"}else{"content"},
        "state":"draft","title":"","collectionType":"collection","objects":[],"units":[],"settings":view.default_settings()?,
        "arrangementConfirmed":false,"previews":[],"operationIds":[op]});
    let r = &entry["target"];
    if !r.is_null() {
        let row = bound_target(view, r)?;
        let ctx = view.context(r)?;
        d["title"] = json!(row["title"].as_str().unwrap_or_default());
        d["arrangement"] = r["kind"].clone();
        d["arrangementConfirmed"] = json!(true);
        d["changes"] = json!({"id":format!("changes-{id}"),"target":r,"additions":[],"replacements":[],"state":"applied"});
        inherit(view, &mut d, r, &ctx)?;
        if r["kind"] == "collection" {
            collection(view, &mut d, r, &row, &ctx)?;
        } else {
            work(view, &mut d, r, &row, &ctx)?;
        }
    } else if matches!(intent, "work" | "collection") {
        d["arrangement"] = json!(intent);
        d["arrangementConfirmed"] = json!(true);
    }
    if intent == "preview" {
        d["settings"]["preview"] = json!("uploaded");
    }
    Ok(d)
}
