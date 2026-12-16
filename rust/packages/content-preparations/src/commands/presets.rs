//! Versioned, reusable editor setups. Capture, changes to the default and
//! the receipt share one transaction. A saved setup has no release authority.
use super::super::{Record, next_revision};
use super::{
    Edit, Editor, Effect, Error, Result, Transaction, Value, access, blockers, conflict, editable,
    error, fingerprint, get_current, identifier, inference, invalid, json, list, persist, revision,
    scoped, text, validation,
};
use std::collections::HashSet;
mod projection;
use projection::{reusable, select};

/// Every version and default read is scoped to this Creator and fenced
/// against concurrent insertions. Read setup metadata from the same snapshot.
pub trait Setups: Editor {
    fn history(&self, id: &str) -> super::super::Result<Vec<Value>>;
    fn capture_setup(&self, work: &Value) -> super::super::Result<Value>;
    /// Require complete settings including valid templates, destinations
    /// and timing. Empty managed preview selections are draft-only.
    fn validate_setup(&self, settings: &Value) -> super::super::Result<()>;
}

#[derive(Clone, Copy)]
pub enum Preset<'a> {
    Capture {
        source: Edit<'a>,
        new_id: &'a str,
        input: &'a Value,
    },
    Change {
        preset: Edit<'a>,
        input: &'a Value,
    },
    Apply {
        target: Edit<'a>,
        id: &'a str,
        reviewed_revision: Option<u64>,
    },
}

pub(super) fn owned(view: &impl Editor, row: &Value) -> Result<()> {
    if row["creatorId"] != view.scope().creator
        || row
            .get("tenantId")
            .is_some_and(|id| id != view.scope().tenant)
        || row.get("cellId").is_some_and(|id| id != view.scope().cell)
    {
        return Err(Error::AccessDenied.into());
    }
    identifier(text(&row["id"])?)?;
    if revision(&row["revision"])? == 0 {
        return Err(conflict());
    }
    Ok(())
}

pub fn presets(view: &impl Editor) -> Result<Vec<Value>> {
    access(view, false)?;
    let rows = view.presets()?;
    let mut seen = HashSet::new();
    for row in &rows {
        owned(view, row)?;
        if !seen.insert(&row["id"]) {
            return Err(conflict());
        }
    }
    Ok(rows)
}

pub fn versions(view: &impl Setups, id: &str) -> Result<Vec<Value>> {
    access(view, false)?;
    let mut history = view.history(identifier(id)?)?;
    let mut seen = HashSet::new();
    for row in &history {
        owned(view, row)?;
        if row["id"] != id || !seen.insert(&row["revision"]) {
            return Err(conflict());
        }
    }
    history.sort_by_key(|p| std::cmp::Reverse(p["revision"].as_u64()));
    Ok(history)
}

fn work(view: &impl Editor, r: &Value) -> Result<Option<Value>> {
    let id = identifier(text(&r["id"])?)?;
    let row = view.read(Record::Work, id)?;
    if row.as_ref().is_some_and(|v| {
        v["workId"] != id
            || !scoped(view, v)
            || !v["deletedAt"].is_null()
            || !v["archivedAt"].is_null()
    }) {
        return Err(Error::ContentHeld.into());
    }
    Ok(row)
}

fn media(view: &impl Editor, d: &Value) -> Result<String> {
    let mut kinds: Vec<String> = vec![];
    for item in list(&d["objects"])?
        .iter()
        .filter(|o| o["role"] == "original")
    {
        kinds.push(text(&item["media"])?.to_owned());
    }
    if kinds.is_empty() {
        for r in list(&d["units"])?.iter().filter(|r| r["kind"] == "work") {
            if let Some(row) = work(view, r)? {
                let mut kind = text(&row["kind"])?;
                if kind == "gallery" {
                    let assets = super::begin::checked_components(view, text(&r["id"])?)?;
                    if !assets.is_empty() && assets.iter().all(|a| a["kind"] == "image") {
                        kind = "image";
                    }
                }
                kinds.push(kind.to_owned());
            }
        }
    }
    let first = kinds.first().map(String::as_str).unwrap_or("any");
    Ok(if kinds.iter().all(|value| value == first) {
        first
    } else {
        "mixed"
    }
    .to_owned())
}
fn key(settings: &Value) -> Value {
    let a = &settings["applicability"];
    json!([
        a["arrangement"],
        a["media"],
        a["previewOrigin"],
        a["collectionType"]
    ])
}
pub(super) fn normalize(view: &impl Setups, row: &mut Value) -> Result<()> {
    let name = row["name"].as_str().unwrap_or_default();
    let a = &row["applicability"];
    if super::choices::blank(name)
        || name.encode_utf16().count() > 80
        || !matches!(
            a["arrangement"].as_str(),
            Some("work" | "collection" | "separate_works")
        )
        || !matches!(
            a["media"].as_str(),
            Some(
                "any"
                    | "image"
                    | "gallery"
                    | "video"
                    | "audio"
                    | "literature"
                    | "article"
                    | "animation"
                    | "mixed"
            )
        )
        || a.get("previewOrigin").is_some_and(|v| {
            !matches!(
                v.as_str(),
                Some(
                    "uploaded_original"
                        | "uploaded_prepared"
                        | "existing"
                        | "authored"
                        | "external_reference"
                )
            )
        })
    {
        return Err(invalid("Choose a valid preset name and applicability."));
    }
    if a.get("collectionType").is_some_and(|v| {
        a["arrangement"] != "collection"
            || !matches!(
                v.as_str(),
                Some("collection" | "gallery" | "series" | "playlist" | "volume")
            )
    }) {
        return Err(invalid(
            "Choose a supported grouping shape for this preset.",
        ));
    }
    let app = select(
        a,
        &["arrangement", "media", "previewOrigin", "collectionType"],
    );
    let trimmed = super::blocks::trim(name).to_owned();
    let settings = &row["settings"];
    validation::draft(&json!({"objects":[],"settings":settings}))?;
    view.validate_setup(settings)?;
    let projected = reusable(settings)?;
    *row = json!({"id":row["id"],"creatorId":view.scope().creator,"schemaVersion":1,"name":trimmed,
        "applicability":app,"revision":row["revision"],"archived":row["archived"]==true,
        "isDefault":row["archived"]!=true&&row["isDefault"]==true,"settings":projected});
    Ok(())
}
fn capture(view: &impl Setups, source: Edit<'_>, id: &str, input: &Value) -> Result<Value> {
    let d = get_current(view, source.id)?;
    if d["revision"] != source.expected_revision
        || list(&d["units"])?.is_empty()
        || !blockers(&d)?.is_empty()
    {
        return Err(error(
            409,
            "preset_incompatible",
            "Save a ready content unit before capturing its setup.",
        ));
    }
    let mut settings = d["settings"].clone();
    if settings["metadata"].is_null()
        && let Some(r) = list(&d["units"])?.iter().find(|r| r["kind"] == "work")
        && let Some(row) = work(view, r)?
    {
        let setup = view.capture_setup(&row)?;
        let profile = &setup["profile"];
        let mut overrides = list(&profile["overrides"])?
            .iter()
            .filter(|v| v["publicationId"].is_null())
            .cloned()
            .collect::<Vec<_>>();
        if let Some(publications) = setup.get("publicationSettings") {
            for p in list(publications)? {
                let mut o = select(p, &["destination", "accountId", "values"]);
                if let Some(ids) = p.get("galleries") {
                    o["targetIds"] = ids.clone();
                }
                overrides.push(o);
            }
        }
        settings["metadata"] = json!({"shared":profile["shared"],"overrides":overrides});
    }
    let mut app = json!({"arrangement":d["arrangement"],"media":media(view,&d)?});
    if d["arrangement"] == "collection" {
        app["collectionType"] = settings["structure"]
            .get("collectionType")
            .unwrap_or(&d["collectionType"])
            .clone();
    }
    Ok(
        json!({"id":identifier(id)?,"name":input["name"],"revision":1,"applicability":app,"settings":settings,"isDefault":input["isDefault"]==true}),
    )
}
fn change(view: &impl Setups, preset: Edit<'_>, input: &Value, rows: &[Value]) -> Result<Value> {
    let mut next = rows
        .iter()
        .find(|p| p["id"] == preset.id && p["revision"] == preset.expected_revision)
        .cloned()
        .ok_or_else(conflict)?;
    if !input.as_object().is_some_and(|fields| {
        fields.keys().all(|k| {
            matches!(
                k.as_str(),
                "name" | "isDefault" | "archived" | "workflowId" | "workflowRevision"
            )
        })
    }) || ["isDefault", "archived"]
        .iter()
        .any(|&key| input.get(key).is_some_and(|v| !v.is_boolean()))
    {
        return Err(invalid("Choose valid preset changes."));
    }
    for name in ["name", "isDefault", "archived"] {
        if let Some(v) = input.get(name).filter(|v| !v.is_null()) {
            next[name] = v.clone();
        }
    }
    if let Some(id) = input.get("workflowId").filter(|v| !v.is_null()) {
        let d = get_current(view, text(id)?)?;
        if d["revision"] != input["workflowRevision"]
            || list(&d["units"])?.is_empty()
            || !blockers(&d)?.is_empty()
            || d["arrangement"] != next["applicability"]["arrangement"]
        {
            return Err(error(
                409,
                "preset_incompatible",
                "Choose a saved matching content unit before updating the preset.",
            ));
        }
        next["settings"] = d["settings"].clone();
    }
    next["revision"] = json!(next_revision(&next["revision"])?);
    Ok(next)
}
fn match_settings(
    view: &impl Setups,
    d: &mut Value,
    id: &str,
    reviewed: Option<u64>,
) -> Result<()> {
    let items = list(&d["objects"])?;
    let has_preview = items
        .iter()
        .any(|o| o["role"] == "preview" && o["provenance"] == "uploaded_prepared");
    let proposed = inference(&d["entry"], items);
    let arrangement = d.get("arrangement").unwrap_or(&proposed["arrangement"]);
    let kind = d["settings"]["structure"]
        .get("collectionType")
        .unwrap_or(&d["collectionType"]);
    let media = media(view, d)?;
    let candidate = presets(view)?
        .into_iter()
        .find(|p| {
            let a = &p["applicability"];
            p["id"] == id
                && p["archived"] != true
                && a["arrangement"] == *arrangement
                && (a["collectionType"].is_null() || a["collectionType"] == *kind)
                && (a["media"] == media || a["media"] == "any")
                && (a["previewOrigin"].is_null()
                    || has_preview && a["previewOrigin"] == "uploaded_prepared")
        })
        .ok_or_else(|| {
            error(
                400,
                "preset_incompatible",
                "Choose a preset matching this Creator, arrangement, media, and preview source.",
            )
        })?;
    if reviewed.is_some_and(|v| candidate["revision"] != v) {
        return Err(error(
            409,
            "revision_conflict",
            "This saved setup changed. Cancel and choose it again to review its current settings.",
        ));
    }
    d["settings"] = candidate["settings"].clone();
    d["preset"] = select(&candidate, &["id", "name", "revision"]);
    if !d["settings"].is_object() {
        return Err(conflict());
    }
    if has_preview {
        d["settings"]["preview"] = json!("uploaded");
    }
    Ok(())
}

pub(super) fn version(changes: &mut Vec<Effect>, value: Value) -> Result<()> {
    let key = format!(
        "{}:{}",
        identifier(text(&value["id"])?)?,
        revision(&value["revision"])?
    );
    changes.push(Effect::InsertPresetVersion {
        id: key,
        value: value.clone(),
    });
    changes.push(Effect::PutPreset { value });
    Ok(())
}
impl Preset<'_> {
    fn input(self) -> Result<Value> {
        Ok(match self {
            Self::Capture { source, input, .. } => {
                json!({"action":"preset","id":source.id,"expectedRevision":source.expected_revision,"input":input})
            }
            Self::Change { preset, input } => {
                json!({"action":"revise-preset","id":preset.id,"expectedRevision":preset.expected_revision,"input":input})
            }
            Self::Apply {
                target,
                id,
                reviewed_revision,
            } => {
                let mut request = json!({"action":"apply-preset","id":target.id,"expectedRevision":target.expected_revision,"presetId":id});
                if let Some(rev) = reviewed_revision {
                    if !(1..=9_007_199_254_740_991).contains(&rev) {
                        return Err(invalid("Choose a valid reviewed preset version."));
                    }
                    request["expectedPresetRevision"] = json!(rev);
                }
                request
            }
        })
    }
    fn replay(self, view: &impl Setups, op: &str, value: &Value) -> Result<()> {
        if let Self::Apply {
            target,
            id,
            reviewed_revision,
        } = self
        {
            if !scoped(view, value)
                || value["id"] != target.id
                || value["state"] != "draft"
                || value["schemaVersion"] != 1
                || value["revision"].as_u64() != target.expected_revision.checked_add(1)
                || value["preset"]["id"] != id
                || reviewed_revision.is_some_and(|rev| value["preset"]["revision"] != rev)
                || list(&value["operationIds"])?
                    .last()
                    .is_none_or(|last| last != op)
            {
                return Err(conflict());
            }
            return Ok(());
        }
        owned(view, value)?;
        if let Self::Change { preset, .. } = self {
            if value["id"] != preset.id
                || value["revision"].as_u64() != preset.expected_revision.checked_add(1)
            {
                return Err(conflict());
            }
        } else if value["revision"] != 1 {
            return Err(conflict());
        }
        // Defaults and current versions may have changed. A capture or
        // version-edit retry must match the immutable history row.
        if !versions(view, text(&value["id"])?)?.contains(value) {
            return Err(conflict());
        }
        Ok(())
    }
}

/// Execute under the same receipt namespace as draft commands. Commit every
/// immutable version before its current projection in the same transaction.
/// Reject a version collision or a concurrent change to a matching default.
pub fn preset(
    view: &impl Setups,
    operation: &str,
    at: &str,
    action: Preset<'_>,
) -> Result<Transaction> {
    access(view, false)?;
    identifier(operation).map_err(|_| invalid("Use a stable operation identity."))?;
    time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
        .map_err(|_| Error::InvalidInput)?;
    let digest = fingerprint(&action.input()?);
    if let Some(mut receipt) = view.read(Record::Receipt, operation)? {
        if receipt["digest"] != digest {
            return Err(error(
                409,
                "revision_conflict",
                "This operation identity was used with different content.",
            ));
        }
        let result = receipt["result"].take();
        action.replay(view, operation, &result)?;
        return Ok(Transaction {
            result,
            writes: vec![],
        });
    }
    let mut writes = vec![];
    let result = match action {
        Preset::Apply {
            target,
            id,
            reviewed_revision,
        } => {
            let mut draft = editable(view, target)?;
            match_settings(view, &mut draft, id, reviewed_revision)?;
            persist(view, &mut draft, operation, at, &mut writes)?;
            draft
        }
        _ => {
            let rows = presets(view)?;
            let mut current = match action {
                Preset::Capture {
                    source,
                    new_id,
                    input,
                } => {
                    if rows.iter().any(|p| p["id"] == new_id) || !versions(view, new_id)?.is_empty()
                    {
                        return Err(conflict());
                    }
                    capture(view, source, new_id, input)?
                }
                Preset::Change { preset, input } => change(view, preset, input, &rows)?,
                Preset::Apply { .. } => return Err(conflict()),
            };
            normalize(view, &mut current)?;
            if current["isDefault"] == true {
                let exact = key(&current);
                for mut other in rows.into_iter().filter(|p| {
                    p["id"] != current["id"] && p["isDefault"] == true && key(p) == exact
                }) {
                    other["isDefault"] = json!(false);
                    other["revision"] = json!(next_revision(&other["revision"])?);
                    version(&mut writes, other)?;
                }
            }
            version(&mut writes, current.clone())?;
            current
        }
    };
    writes.push(Effect::InsertReceipt {
        id: operation.to_owned(),
        value: json!({"digest":digest,"createdAt":at,"result":result}),
    });
    Ok(Transaction { result, writes })
}
