//! Changes to the editor are projections on a private draft only. They cannot
//! alter an existing Work's identity or apply its changes to the catalogue.
use super::{Editor, Error, Result, Value, choices, error, invalid, json, list, manager};
use std::collections::HashSet;

const FIELDS: &[&str] = &[
    "title",
    "arrangement",
    "arrangementConfirmed",
    "checkpoint",
    "settings",
    "classifications",
    "objectOrder",
    "pendingOrder",
    "primaryId",
    "componentMetadata",
    "childCollectionIds",
];

fn distinct(ids: &Value, max: usize, message: &'static str) -> Result<()> {
    let entries = ids.as_array().ok_or_else(|| invalid(message))?;
    let mut seen = HashSet::new();
    if entries.len() > max
        || !entries
            .iter()
            .all(|id| id.as_str().is_some_and(|s| !s.is_empty() && seen.insert(s)))
    {
        return Err(invalid(message));
    }
    Ok(())
}

fn children(d: &mut Value, ids: &Value) -> Result<()> {
    const MSG: &str = "Choose up to 25 distinct child groupings.";
    distinct(ids, 25, MSG)?;
    let saved = d["hierarchy"]["children"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut allowed = saved.iter().collect::<Vec<_>>();
    allowed.extend(
        list(&d["objects"])?
            .iter()
            .filter(|o| o["role"] == "original" && !o["existingCollection"].is_null())
            .map(|o| &o["existingCollection"]),
    );
    let selected = list(ids)?
        .iter()
        .map(|id| {
            allowed
                .iter()
                .find(|c| c["id"] == *id)
                .map(|v| (*v).clone())
                .ok_or_else(|| invalid(MSG))
        })
        .collect::<Result<Vec<Value>>>()?;
    if saved != selected {
        d["hierarchy"] = json!({"children":selected,"state":"draft"});
    }
    Ok(())
}
fn classifications(d: &mut Value, patch: &Value) -> Result<()> {
    const MSG: &str = "Choose distinct intake objects.";
    let changes = patch.as_array().ok_or_else(|| invalid(MSG))?;
    let mut seen = HashSet::new();
    if changes.len() > 250 || changes.iter().any(|c| !seen.insert(&c["id"])) {
        return Err(invalid(MSG));
    }
    for change in changes {
        let objects = list(&d["objects"])?;
        let index = objects
            .iter()
            .position(|o| o["id"] == change["id"])
            .ok_or_else(|| invalid("An intake object changed."))?;
        let old = &objects[index];
        if !old["result"].is_null()
            && old["existingCollection"].is_null()
            && old["role"] != change["role"]
        {
            return Err(error(
                409,
                "revision_conflict",
                "This object already belongs to a saved Work. Edit its supporting relationships without changing its identity.",
            ));
        }
        let units = list(&d["units"])?;
        let allowed = |id: &Value| {
            id.is_string()
                && (objects
                    .iter()
                    .any(|o| o["id"] == *id && o["role"] == "original")
                    || d["entry"]["target"]["id"] == *id
                    || units.iter().any(|u| u["id"] == *id))
        };
        if !change["targets"]
            .as_array()
            .is_some_and(|ids| ids.iter().all(allowed))
        {
            return Err(invalid("Choose targets from this preparation."));
        }
        let object = &mut d["objects"][index];
        object["role"] = change["role"].clone();
        object["targets"] = change["targets"].clone();
        if object["role"] == "preview" && object["sourceFileId"].is_string() {
            object["provenance"] = json!("uploaded_prepared");
        }
    }
    Ok(())
}

fn components(d: &mut Value, p: &Value) -> Result<()> {
    let bindings = [
        ("pendingOrder", "orderedIds"),
        ("primaryId", "primaryId"),
        ("componentMetadata", "componentMetadata"),
    ];
    if !bindings.iter().any(|(name, _)| p.get(name).is_some()) {
        return Ok(());
    }
    let changes = d
        .get_mut("changes")
        .filter(|v| v.is_object())
        .ok_or_else(|| invalid("Choose an existing content unit before editing its contents."))?;
    if bindings
        .iter()
        .any(|(source, key)| p.get(source).is_some_and(|v| changes[*key] != *v))
    {
        changes["state"] = json!("draft");
    }
    if let Some(ids) = p.get("pendingOrder") {
        const MSG: &str = "Choose distinct existing or staged content references.";
        distinct(ids, 250, MSG)?;
        let order = list(ids)?;
        let saved = list(&changes["orderedIds"])?;
        let staged = list(&changes["additions"])?;
        if !order
            .iter()
            .all(|id| saved.contains(id) || staged.contains(id))
        {
            return Err(invalid(MSG));
        }
        changes["orderedIds"] = ids.clone();
        if changes["primaryId"].is_string() && !order.contains(&changes["primaryId"]) {
            if let Some(first) = order.first() {
                changes["primaryId"] = first.clone();
            } else {
                changes
                    .as_object_mut()
                    .ok_or(Error::InvalidInput)?
                    .remove("primaryId");
            }
        }
        if let Some(fields) = changes
            .get_mut("componentMetadata")
            .and_then(Value::as_object_mut)
        {
            fields.retain(|id, _| order.iter().any(|value| value == id.as_str()));
        }
    }
    if let Some(primary) = p.get("primaryId") {
        if !list(&changes["orderedIds"])?.contains(primary) {
            return Err(invalid("Choose a retained component as primary."));
        }
        changes["primaryId"] = primary.clone();
    }
    if let Some(m) = p.get("componentMetadata") {
        let map = m
            .as_object()
            .filter(|v| v.len() <= 250)
            .ok_or_else(|| invalid("Choose bounded component details."))?;
        let order = list(&changes["orderedIds"])?;
        for (id, pair) in map {
            if !order.iter().any(|v| v == id)
                || !pair.as_object().is_some_and(|fields| {
                    fields.iter().all(|(key, v)| {
                        matches!(key.as_str(), "caption" | "altText")
                            && v.as_str().is_some_and(|s| s.encode_utf16().count() <= 2000)
                    })
                })
            {
                return Err(invalid("Choose valid captions and alternative text."));
            }
        }
        changes["componentMetadata"] = m.clone();
    }
    Ok(())
}

pub(super) fn revise(view: &impl Editor, d: &mut Value, p: &Value) -> Result<()> {
    if !p
        .as_object()
        .is_some_and(|fields| fields.keys().all(|key| FIELDS.contains(&key.as_str())))
    {
        return Err(invalid("Unsupported preparation change."));
    }
    if let Some(title) = p.get("title") {
        if !title
            .as_str()
            .is_some_and(|s| s.encode_utf16().count() <= 300)
        {
            return Err(invalid("Use a title of up to 300 characters."));
        }
        d["title"] = title.clone();
    }
    if let Some(arrangement) = p.get("arrangement") {
        if !list(&d["units"])?.is_empty() && d["arrangement"] != *arrangement {
            return Err(error(
                409,
                "revision_conflict",
                "Saved Works keep their identities. Start another preparation to use a different arrangement.",
            ));
        }
        if arrangement == "collection" {
            manager(view, true)?;
        }
        if !matches!(
            arrangement.as_str(),
            Some("work" | "collection" | "separate_works")
        ) || !d["entry"]["target"].is_null() && *arrangement != d["entry"]["target"]["kind"]
        {
            return Err(invalid("Keep additions within the selected content unit."));
        }
        d["arrangement"] = arrangement.clone();
    }
    if let Some(yes) = p.get("arrangementConfirmed") {
        if !yes.is_boolean() {
            return Err(invalid("Confirm the proposed arrangement."));
        }
        d["arrangementConfirmed"] = yes.clone();
    }
    if let Some(section) = p.get("checkpoint") {
        if !matches!(
            section.as_str(),
            Some("content" | "organize" | "access" | "preview" | "publish" | "announce" | "review")
        ) {
            return Err(invalid("Choose a preparation section."));
        }
        d["checkpoint"] = section.clone();
    }
    if let Some(settings) = p.get("settings") {
        d["settings"] = settings.clone();
    }
    if let Some(ids) = p.get("childCollectionIds") {
        children(d, ids)?;
    }
    if let Some(items) = p.get("classifications") {
        classifications(d, items)?;
    }
    if let Some(ids) = p.get("objectOrder") {
        const MSG: &str = "Include each intake object exactly once.";
        let objects = list(&d["objects"])?;
        distinct(ids, objects.len(), MSG)?;
        if list(ids)?.len() != objects.len() {
            return Err(invalid(MSG));
        }
        let order = list(ids)?
            .iter()
            .map(|id| {
                objects
                    .iter()
                    .find(|o| o["id"] == *id)
                    .cloned()
                    .ok_or_else(|| invalid(MSG))
            })
            .collect::<Result<Vec<_>>>()?;
        d["objects"] = Value::Array(order);
    }
    components(d, p)?;
    let inferred = choices::inference(&d["entry"], list(&d["objects"])?);
    if d["arrangement"].is_null()
        || (inferred["needsChoice"] == false
            && d["entry"]["target"].is_null()
            && d["entry"]["intent"] == "new"
            && d["arrangementConfirmed"] != true)
    {
        d["arrangement"] = inferred["arrangement"].clone();
    }
    Ok(())
}

fn current(view: &impl Editor, r: &mut Value) -> Result<()> {
    use super::{Record, bound_target, identifier, revision, text};
    let kind = match r["kind"].as_str() {
        Some("work") => Record::Work,
        Some("collection") => {
            manager(view, false)?;
            Record::Collection
        }
        _ => return Err(Error::InvalidInput.into()),
    };
    let row = view
        .read(kind, identifier(text(&r["id"])?)?)?
        .ok_or_else(|| {
            error(
                404,
                "not_found",
                "A referenced content unit is unavailable.",
            )
        })?;
    r["revision"] = json!(revision(row.get("revision").unwrap_or(&Value::from(0)))?);
    bound_target(view, r)?;
    Ok(())
}

pub(super) fn refresh(view: &impl Editor, d: &mut Value) -> Result<()> {
    for reference in d["units"].as_array_mut().ok_or(Error::InvalidInput)? {
        current(view, reference)?;
    }
    for o in d["objects"].as_array_mut().ok_or(Error::InvalidInput)? {
        for name in ["existingCollection", "existingWork", "result"] {
            if let Some(reference) = o.get_mut(name) {
                current(view, reference)?;
            }
        }
    }
    if let Some(r) = d["entry"].get_mut("target") {
        current(view, r)?;
    }
    if let Some(h) = d.get_mut("hierarchy") {
        for r in h["children"].as_array_mut().ok_or(Error::InvalidInput)? {
            current(view, r)?;
        }
        h["state"] = json!("draft");
    }
    if let Some(changes) = d.get_mut("changes") {
        let reference = changes.get_mut("target").ok_or(Error::InvalidInput)?;
        current(view, reference)?;
        let mut ids = if reference["kind"] == "collection" {
            view.context(reference)?.direct
        } else {
            super::begin::components(view, super::text(&reference["id"])?)?.0
        };
        for id in list(&changes["additions"])? {
            ids.push(super::text(id)?.to_owned());
        }
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        changes["orderedIds"] = json!(ids);
        changes["state"] = json!("draft");
    }
    for preview in d["previews"].as_array_mut().ok_or(Error::InvalidInput)? {
        current(view, preview.get_mut("target").ok_or(Error::InvalidInput)?)?;
        preview
            .as_object_mut()
            .ok_or(Error::InvalidInput)?
            .remove("representationIds");
    }
    Ok(())
}
