use super::eligibility::Selection;
use super::{
    Error, Evidence, Failure, Result, Studio, Value, bound_target, conflict, error, fingerprint,
    identifier, issue, json, list, representations, text, unavailable, wrong_home,
};
use std::collections::HashSet;

pub(super) struct Output {
    pub outputs: Vec<Value>,
    pub full: Vec<Value>,
    pub relationships: Vec<Value>,
    pub previous: Vec<Value>,
    pub publications: Value,
    pub summaries: Vec<Value>,
}

fn previews(
    view: &impl Studio,
    host: &impl Evidence,
    draft: &Value,
    recipes: &Value,
) -> Result<representations::Prepared> {
    let relationships = list(&draft["previews"])?;
    let mut outputs = vec![];
    for relationship in relationships {
        let Some(ids) = relationship.get("representationIds") else {
            continue;
        };
        for id in list(ids)? {
            let id = identifier(text(id)?)?;
            let preview = host.representation(id)?.ok_or_else(conflict)?;
            if preview["kind"] != "preview"
                || preview["relationshipId"] != relationship["id"]
                || preview["subject"] != relationship["target"]
                || wrong_home(view, &preview)
            {
                return Err(conflict());
            }
            representations::verified(&preview, id)?;
            outputs.push(preview);
        }
    }
    if outputs.is_empty() {
        return representations::previews(view, host, draft, recipes);
    }
    Ok(representations::Prepared {
        outputs,
        relationships: relationships.to_vec(),
    })
}

fn live(p: &Value) -> bool {
    p["status"] == "live" && matches!(p["visibility"].as_str(), Some("public" | "unlisted"))
}

fn bound_manifest(p: &Value) -> Option<&Value> {
    let value = &p["providerData"]["contentRepresentation"]["manifest"];
    (value["schemaVersion"] == 1).then_some(value)
}

fn summary(work: &Value, native: &[Value], output: &Value) -> Result<Value> {
    let mut files = vec![];
    let mut images = vec![];
    let components = list(&output["assets"])?;
    for asset in components {
        let file = &asset["file"];
        if asset["kind"] == "document" {
            let mut projected =
                json!({"id":asset["id"],"mime":file["mimeType"],"bytes":file["sizeBytes"]});
            if let Some(name) = file.get("filename") {
                projected["filename"] = name.clone();
            }
            files.push(projected);
        }
        if asset["kind"] == "image" {
            let mut projected =
                json!({"id":asset["id"],"altText":asset["altText"].as_str().unwrap_or("")});
            if let Some(caption) = asset.get("caption") {
                projected["caption"] = caption.clone();
            }
            images.push(projected);
        }
    }
    let mut summary = json!({"workId":work["workId"],"revision":output["subject"]["revision"],
        "representation":output["kind"],"representationId":output["id"],
        "files":files,"images":images,"components":components.len(),
        "hasText":output["body"].as_array().is_some_and(|blocks|!blocks.is_empty())});
    if let Some(title) = native
        .first()
        .and_then(|p| p["metadataOverrides"].get("title"))
        .filter(|v| !v.is_null())
        .or_else(|| work.get("title"))
    {
        summary["title"] = title.clone();
    }
    if let Some(body) = output.get("body") {
        summary["body"] = body.clone();
    }
    Ok(summary)
}

pub(super) fn native(view: &impl Studio, host: &impl Evidence, id: &str) -> Result<Vec<Value>> {
    let mut ids = HashSet::new();
    let mut rows = vec![];
    for row in host.publications(id)? {
        if wrong_home(view, &row) || row.get("workId").is_some_and(|work| work != id) {
            return Err(Error::AccessDenied.into());
        }
        if host.is_native(text(&row["destination"])?) {
            if !ids.insert(text(&row["publicationId"])?.to_owned()) {
                return Err(unavailable());
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

pub(super) fn collect(
    view: &impl Studio,
    host: &impl Evidence,
    draft: &Value,
    recipes: &Value,
    selection: Selection,
) -> Result<Output> {
    let units = list(&draft["units"])?;
    let mut targets = vec![];
    let mut seen = HashSet::new();
    // Bind all targets and evaluate holds before requesting private media.
    let stored = list(&draft["previews"])?.iter().any(|p| {
        p["representationIds"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
    });
    let resolve = |r: &Value| {
        let row = if r["kind"] == "work" && !stored {
            representations::preview_source(view, r)?
        } else {
            bound_target(view, r)?
        };
        if wrong_home(view, r) || wrong_home(view, &row) {
            return Err(Failure::from(Error::AccessDenied));
        }
        Ok(row)
    };
    if let Some(target) = draft["entry"].get("target") {
        resolve(target)?;
    }
    for unit in units {
        let work = resolve(unit)?;
        if unit["kind"] != "work" {
            continue;
        }
        let id = identifier(text(&unit["id"])?)?;
        if !seen.insert(id) {
            return Err(conflict());
        }
        if !host.publish_allowed(&work)? {
            return Err(error(
                423,
                "content_held",
                "A selected Work has an active publication hold.",
            ));
        }
        targets.push((id, unit, work, native(view, host, id)?));
    }
    let prepared = previews(view, host, draft, recipes)?;
    let mut out = Output {
        outputs: vec![],
        full: vec![],
        previous: vec![],
        summaries: vec![],
        relationships: prepared.relationships,
        publications: json!({}),
    };
    for (id, unit, work, rows) in targets {
        out.publications[id] = json!(fingerprint(&json!(rows)));
        let mut preview = prepared.outputs.iter().find(|o| o["subject"]["id"] == id);
        if preview.is_none()
            && let Some(row) = rows.iter().find(|r| live(r))
            && let Some(manifest) = bound_manifest(row)
            && manifest["kind"] == "preview"
            && manifest["subject"]["revision"] == unit["revision"]
        {
            representations::verified(manifest, text(&manifest["id"])?)?;
            host.verify_live_preview(&work, row)?;
            preview = Some(manifest);
        }
        if preview.is_some_and(|p| p["subject"] != *unit || wrong_home(view, p)) {
            return Err(conflict());
        }
        if !draft["releaseScope"].is_null()
            && !list(&draft["releaseScope"]["workIds"])?
                .iter()
                .any(|w| w == id)
            && preview.is_none_or(|p| {
                rows.first()
                    .and_then(bound_manifest)
                    .is_some_and(|m| m["id"] == p["id"])
            })
        {
            continue;
        }
        let output = if selection.preview {
            preview.ok_or_else(|| {
                issue("preview_missing",
                    "Prepare an approved preview for every selected Work. Full originals are never substituted.")
            })?.clone()
        } else {
            representations::full(view, host, unit, false)?
        };
        if selection.full {
            out.full
                .push(representations::full(view, host, unit, true)?);
        }
        for row in rows.iter().filter(|p| live(p)) {
            let revision = match &row["sync"]["localRevision"] {
                Value::Null => String::from("unknown"),
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => return Err(unavailable()),
            };
            out.previous.push(
                json!({"workId":id,"revision":revision,"publicationId":row["publicationId"]}),
            );
        }
        out.summaries.push(summary(&work, &rows, &output)?);
        out.outputs.push(output);
    }
    if out.outputs.is_empty() && !units.iter().any(|r| r["kind"] == "collection") {
        return Err(issue(
            "content_pending",
            "No complete Work representation is ready.",
        ));
    }
    Ok(out)
}
