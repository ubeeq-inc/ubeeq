use super::*;
use crate::{intake, projection::preset};

fn incompatible(message: &'static str) -> Error {
    Error {
        status: 400,
        code: "preset_incompatible",
        message,
    }
}

pub(super) fn original_media(row: &Value) -> Result<Option<&str>> {
    let mut media = None;
    for item in row["objects"]
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .filter(|o| o["role"] == "original")
    {
        let kind = item["media"].as_str().ok_or_else(damaged)?;
        media = Some(if media.is_some_and(|v| v != kind) {
            "mixed"
        } else {
            kind
        });
    }
    Ok(media)
}

pub(super) fn media<'a>(row: &'a Value, state: &'a State<'_>) -> Result<&'a str> {
    if let Some(kind) = original_media(row)? {
        return Ok(kind);
    }
    let mut kinds = Vec::new();
    for reference in row["units"].as_array().ok_or_else(damaged)? {
        if reference["kind"] != "work" {
            continue;
        }
        let id = reference["id"].as_str().ok_or_else(damaged)?;
        let Some(work) = state.work_media.get(id).ok_or_else(damaged)? else {
            continue;
        };
        kinds.push(
            if work.kind == "gallery"
                && !work.gallery_components.is_empty()
                && work.gallery_components.iter().all(|s| s == "image")
            {
                "image"
            } else {
                work.kind.as_str()
            },
        );
    }
    Ok(match kinds.first() {
        None => "any",
        Some(first) if kinds.iter().all(|k| k == first) => first,
        _ => "mixed",
    })
}

fn select<'a>(
    choices: Vec<&'a Value>,
    requested: Option<&Value>,
    kind: &str,
    ty: Option<&str>,
    origin: Option<&str>,
) -> Result<Option<&'a Value>> {
    let explicit = requested.filter(|id| !id.is_null() && *id != "" && *id != false && *id != 0);
    if let Some(id) = explicit {
        return choices.into_iter().find(|p| p["id"] == *id).map(Some).ok_or_else(|| {
            incompatible(
                "Choose a preset matching this Creator, arrangement, media, and preview source.",
            )
        });
    }
    let mut defaults: Vec<_> = choices
        .into_iter()
        .filter(|p| p["isDefault"] == true)
        .collect();
    // Rank within the most specific collection type, then prefer matching
    // media and preview provenance. Ties are a user choice, never first-wins.
    let rank = |p: &&Value| {
        let a = &p["applicability"];
        let typed = ty.is_some() && a["collectionType"].as_str() == ty;
        let exact_kind = a["media"] == kind;
        (
            typed,
            exact_kind,
            exact_kind
                && a.get("previewOrigin").is_none_or(Value::is_string)
                && a["previewOrigin"].as_str() == origin,
        )
    };
    let Some(best) = defaults.iter().map(rank).max() else {
        return Ok(None);
    };
    defaults.retain(|p| rank(p) == best);
    if defaults.len() != 1 {
        return Err(incompatible(
            "Several matching defaults are available. Choose a preset.",
        ));
    }
    Ok(Some(defaults[0]))
}

pub(super) fn choose<'a>(
    scope: Scope<'_>,
    row: &Value,
    presets: &'a [Value],
    requested: Option<&Value>,
    kind: &str,
    origin: Option<&str>,
) -> Result<Option<&'a Value>> {
    let inferred;
    let arrangement = match row["arrangement"].as_str() {
        Some(a) => a,
        None => {
            inferred = intake::suggest(&row["entry"], &row["objects"])?.0;
            inferred["arrangement"].as_str().ok_or_else(damaged)?
        }
    };
    let ty = row["settings"]["structure"]["collectionType"]
        .as_str()
        .or_else(|| row["collectionType"].as_str());
    let mut choices = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for p in presets {
        if !scope.owns_preset(p) || !seen.insert(p["id"].as_str().ok_or_else(damaged)?) {
            return Err(damaged());
        }
        let a = &p["applicability"];
        if p["archived"] == false
            && a["arrangement"] == arrangement
            && (a["collectionType"].is_null()
                || a["collectionType"].as_str().is_some_and(|t| Some(t) == ty))
            && (a["media"] == kind || a["media"] == "any")
            && (a["previewOrigin"].is_null()
                || a["previewOrigin"]
                    .as_str()
                    .is_some_and(|v| Some(v) == origin))
        {
            choices.push(p);
        }
    }
    select(choices, requested, kind, ty, origin)
}

pub(super) fn install(row: &mut Value, selected: &Value, prepared: bool) -> Result<()> {
    let projected = preset(selected)?;
    // A captured preset must contain reusable settings only. Never
    // copy a stored offering, schedule, or hidden payload into a draft.
    if projected["settings"] != selected["settings"] {
        return Err(damaged());
    }
    row["settings"] = projected["settings"].clone();
    row["preset"] =
        json!({"id":selected["id"],"revision":selected["revision"],"name":selected["name"]});
    if prepared {
        row["settings"]["preview"] = json!("uploaded")
    }
    Ok(())
}

impl Command<'_> {
    pub(super) fn apply(&self, scope: Scope<'_>, row: &mut Value, state: &State<'_>) -> Result<()> {
        let kind = media(row, state)?;
        let prepared = row["objects"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .any(|o| o["role"] == "preview" && o["provenance"] == "uploaded_prepared");
        let origin = prepared.then_some("uploaded_prepared");
        let selected =
            choose(scope, row, state.presets, self.preset, kind, origin)?.ok_or(Error {
                status: 409,
                code: "preset_incompatible",
                message: "Choose a matching preset.",
            })?;
        if self.reviewed.is_some_and(|rev| selected["revision"] != rev) {
            return Err(conflict(
                "This saved setup changed. Cancel and choose it again to review its current settings.",
            ));
        }
        install(row, selected, prepared)
    }
}
