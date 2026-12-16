//! Match the reference editor's choice, blocker order and default selection.
//! Incomplete media remains editable and cannot produce an accepted operation.
use super::{
    Editor, Error, Failure, Result, Value, error, fingerprint, json, list, text, validation,
};

pub fn inference(entry: &Value, objects: &[Value]) -> Value {
    let originals = objects.iter().filter(|o| o["role"] == "original");
    let count = originals.clone().count();
    let intent = entry["intent"].as_str();
    let (arrangement, choice) = if entry["target"].is_null()
        && originals
            .clone()
            .any(|o| !o["existingCollection"].is_null())
    {
        ("collection", intent == Some("work") || count > 1)
    } else if let Some(kind) = entry["target"]["kind"].as_str() {
        (kind, false)
    } else if let Some(kind @ ("work" | "collection")) = intent {
        (kind, false)
    } else if count > 1 {
        ("collection", true)
    } else {
        ("work", false)
    };
    json!({"arrangement":arrangement,"needsChoice":choice,"primaryCount":count})
}

pub(super) fn blank(s: &str) -> bool {
    s.chars()
        .all(|c| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
}

pub fn blockers(draft: &Value) -> Result<Vec<Value>> {
    validation::draft(draft)?;
    let objects = list(&draft["objects"])?;
    let active = objects
        .iter()
        .filter(|o| o["role"] != "excluded")
        .collect::<Vec<_>>();
    let originals = active.iter().filter(|o| o["role"] == "original").count();
    let fresh = draft["entry"]["target"].is_null();
    let settings = &draft["settings"];
    let mut result = Vec::new();
    let mut add = |code: &str, message: &str, id: Option<&Value>| {
        let mut row = json!({"code":code,"message":message});
        if let Some(id) = id {
            row["objectId"] = id.clone();
        }
        result.push(row);
    };
    if fresh && active.is_empty() {
        add(
            "missing_original",
            "Upload, write, or select content to prepare.",
            None,
        );
    }
    if fresh && blank(draft["title"].as_str().ok_or(Error::InvalidInput)?) {
        add("missing_title", "Give this content a title.", None);
    }
    if active.iter().any(|o| !o["existingCollection"].is_null())
        && (draft["arrangement"] != "collection"
            || settings["structure"]["collectionType"] != "volume")
    {
        add(
            "hierarchy_required",
            "Choose a Volume to include existing Collections without flattening their contents.",
            None,
        );
    }
    if originals > 0
        && inference(&draft["entry"], objects)["needsChoice"] == true
        && draft["arrangementConfirmed"] != true
    {
        add(
            "arrangement_required",
            "Confirm how these originals should be arranged.",
            None,
        );
    }
    for o in &active {
        let filename = o["filename"].as_str().ok_or(Error::InvalidInput)?;
        let id = Some(&o["id"]);
        if !matches!(o["state"].as_str(), Some("ready" | "reference")) {
            let pending = format!("{filename} is not ready.");
            let message = o["error"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&pending);
            add(
                if o["state"] == "failed" {
                    "processing_failed"
                } else {
                    "processing_pending"
                },
                message,
                id,
            );
        }
        if list(&o["targets"])?.is_empty() {
            if fresh && o["role"] == "preview" {
                add(
                    "ambiguous_file_roles",
                    &format!(
                        "Choose what {filename} promotes, or explicitly prepare a preview-only Work."
                    ),
                    id,
                );
            }
            if originals > 1 && matches!(o["role"].as_str(), Some("cover" | "attachment")) {
                add(
                    "ambiguous_file_roles",
                    &format!(
                        "Choose the Work that {filename} belongs to. Collection covers can also be prepared in Collection management."
                    ),
                    id,
                );
            }
        }
    }
    if settings["preview"] == "uploaded"
        && !active.iter().any(|o| o["role"] == "preview")
        && draft["previews"].as_array().is_none_or(Vec::is_empty)
    {
        add(
            "preview_missing",
            "This setup expects a prepared preview. Upload one and choose its target.",
            None,
        );
    }
    let a = &settings["announce"];
    if a["mode"] != "off" {
        for (slot, message) in [
            (
                a,
                "Select fresh public announcement previews for this setup.",
            ),
            (
                &a["followUp"],
                "Select fresh public previews for the follow-up announcement.",
            ),
        ] {
            if slot["mediaRequirement"] == "select_managed_previews"
                && slot["media"]["mode"] != "managed_previews"
            {
                add("announcement_media_required", message, None);
            }
        }
        for (slot, message) in [
            (a, "Select announcement previews, or choose no media."),
            (
                &a["followUp"],
                "Select follow-up previews, or choose no media.",
            ),
        ] {
            if slot["media"]["mode"] == "managed_previews"
                && list(&slot["media"]["assets"])?.is_empty()
            {
                add("announcement_media_required", message, None);
            }
        }
    }
    Ok(result)
}

fn preset_error(message: &'static str) -> Failure {
    error(400, "preset_incompatible", message)
}

// Retained preset defaults are ranked by type first and then media. An
// ambiguous default is a review decision. Never choose based on storage order.
fn default_preset(view: &impl Editor, draft: &Value, media: &str) -> Result<Option<Value>> {
    let inferred = inference(&draft["entry"], list(&draft["objects"])?);
    let arrangement = draft.get("arrangement").unwrap_or(&inferred["arrangement"]);
    let kind = draft["settings"]["structure"]
        .get("collectionType")
        .unwrap_or(&draft["collectionType"]);
    let mut best = None;
    let mut ambiguous = false;
    for preset in super::presets(view)? {
        let a = &preset["applicability"];
        if preset["creatorId"] != view.scope().creator
            || preset["archived"] == true
            || preset["isDefault"] != true
            || a["arrangement"] != *arrangement
            || !a["collectionType"].is_null() && a["collectionType"] != *kind
            || a["media"] != media && a["media"] != "any"
            || !a["previewOrigin"].is_null()
        {
            continue;
        }
        let rank = (
            !kind.is_null() && a["collectionType"] == *kind,
            a["media"] == media,
        );
        match best.as_ref() {
            Some((prior, _)) if *prior > rank => continue,
            Some((prior, _)) if *prior == rank => ambiguous = true,
            _ => {
                best = Some((rank, preset));
                ambiguous = false;
            }
        }
    }
    if ambiguous {
        return Err(preset_error(
            "Several matching defaults are available. Choose a preset.",
        ));
    }
    Ok(best.map(|(_, p)| p))
}

pub(super) fn apply_defaults(view: &impl Editor, draft: &mut Value) -> Result<()> {
    let objects = list(&draft["objects"])?;
    let mut originals = objects.iter().filter(|o| o["role"] == "original");
    let first = originals
        .next()
        .map(|o| text(&o["media"]))
        .transpose()?
        .unwrap_or("any");
    let media = if originals.all(|o| o["media"] == first) {
        first
    } else {
        "mixed"
    };
    let preview = objects.iter().any(|o| o["role"] == "preview");
    let images = media == "image";
    if draft["preset"].is_null()
        && fingerprint(&draft["settings"]) == fingerprint(&view.default_settings()?)
        && let Some(p) = default_preset(view, draft, media)?
    {
        draft["settings"] = p["settings"].clone();
        if !draft["settings"].is_object() {
            return Err(Error::InvalidInput.into());
        }
        draft["preset"] = json!({"id":text(&p["id"])?,"revision":super::revision(&p["revision"])?,"name":text(&p["name"])?});
        if preview {
            draft["settings"]["preview"] = json!("uploaded");
        }
    }
    if draft["entry"]["target"].is_null() && draft["arrangement"] == "collection" {
        let structure = &draft["settings"]["structure"];
        let kind = structure["collectionType"]
            .as_str()
            .unwrap_or(if images { "gallery" } else { "collection" })
            .to_owned();
        let cover = structure["cover"]
            .as_str()
            .unwrap_or("first_eligible_image")
            .to_owned();
        draft["collectionType"] = json!(kind);
        draft["settings"]["structure"] =
            json!({"collectionType":kind,"order":"intake","cover":cover});
    }
    Ok(())
}
