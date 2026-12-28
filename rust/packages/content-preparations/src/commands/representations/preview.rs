use super::{
    Editor, Error, HashSet, Media, Prepared, Record, Result, Value, active, conflict, files,
    fingerprint, finish, full, held, identifier, json, list, recipes, revision, text, unsupported,
    validate_recipe,
};

fn uploads<'a>(d: &'a Value, id: &str) -> Result<Vec<&'a Value>> {
    let items = list(&d["objects"])?;
    let aliases: HashSet<&str> = items
        .iter()
        .filter(|o| o["result"]["id"] == id || o["existingWork"]["id"] == id)
        .filter_map(|o| o["id"].as_str())
        .collect();
    let target = &d["entry"]["target"];
    let mut uploads = vec![];
    for item in items.iter().filter(|o| o["role"] == "preview") {
        let targets = list(&item["targets"])?;
        if (targets.is_empty() && target["id"] == id)
            || targets.iter().any(|t| {
                t == id
                    || target["kind"] == "collection" && t == &target["id"]
                    || t.as_str().is_some_and(|v| aliases.contains(v))
            })
        {
            uploads.push(item);
        }
    }
    Ok(uploads)
}
fn reusable(row: &Value, id: &str, current: u64) -> Result<bool> {
    Ok(row["target"]["id"] == id
        && row["target"]["revision"] == current
        && list(&row["components"])?.iter().all(|c| {
            matches!(
                c["recipe"]["kind"].as_str(),
                Some("uploaded_prepared" | "independent")
            )
        }))
}
pub(in crate::commands) fn verified(manifest: &Value, id: &str) -> Result<()> {
    let mut value = manifest.clone();
    if value
        .as_object_mut()
        .and_then(|m| m.remove("id"))
        .as_ref()
        .is_none_or(|v| v != id)
        || value["schemaVersion"] != 1
        || fingerprint(&value) != id
    {
        return Err(conflict());
    }
    Ok(())
}
fn reuse(media: &impl Media, previous: &Value, target: &Value, out: &mut Prepared) -> Result<()> {
    let Some(ids) = previous["representationIds"]
        .as_array()
        .filter(|v| !v.is_empty())
    else {
        return Ok(());
    };
    let mut rows = Vec::new();
    for id in ids {
        let id = identifier(text(id)?)?;
        let Some(row) = media.representation(id)? else {
            return Ok(());
        };
        if row["subject"] != *target
            || row["kind"] != "preview"
            || row["relationshipId"] != previous["id"]
        {
            return Err(conflict());
        }
        verified(&row, id)?;
        rows.push(row);
    }
    out.outputs.extend(rows);
    out.relationships.push(previous.clone());
    Ok(())
}

#[derive(Default)]
struct Parts {
    assets: Vec<Value>,
    // Independent Works contribute a body array even when they contain
    // only media. Omitting that array changes the canonical preview ID.
    body: Option<Vec<Value>>,
    components: Vec<Value>,
}
impl Parts {
    fn add(&mut self, view: &impl Editor, media: &impl Media, object: &Value) -> Result<()> {
        if !object["existingWork"].is_null() {
            let reference = &object["existingWork"];
            let id = identifier(text(&reference["id"])?)?;
            if !view
                .read(Record::Work, id)?
                .is_some_and(|w| active(view, &w, id) && w["revision"] == reference["revision"])
            {
                return Err(held("The independent promotional Work changed."));
            }
            let result = full(view, media, reference, false)?;
            let object_id = identifier(text(&object["id"])?)?;
            let recipe = json!({"kind":"independent","regenerable":false});
            for source in list(&result["assets"])? {
                let mut value = source.clone();
                value["id"] = json!(format!("{object_id}-{}", text(&source["id"])?));
                value["role"] = json!("preview");
                value["recipe"] = recipe.clone();
                self.assets.push(value);
            }
            let body = self.body.get_or_insert_default();
            if let Some(blocks) = result["body"].as_array() {
                body.extend(blocks.iter().cloned());
            }
            self.components.push(json!({"workId":id,"sourceRevision":revision(&reference["revision"])?.to_string(),"recipe":recipe}));
        } else {
            let asset = files::upload(view, media, object)?;
            self.components.push(json!({"intakeId":asset["id"],"sourceRevision":asset["sourceChecksum"],"recipe":asset["recipe"]}));
            self.assets.push(asset);
        }
        Ok(())
    }
    fn generate(
        &mut self,
        view: &impl Editor,
        media: &impl Media,
        work: &Value,
        relationship: &str,
        recipe: &Value,
    ) -> Result<()> {
        validate_recipe(recipe)?;
        let id = identifier(text(&work["workId"])?)?;
        match recipe["kind"].as_str() {
            Some("text") => {
                self.body.get_or_insert_default().push(recipes::excerpt(
                    work,
                    relationship,
                    recipe,
                )?);
                self.components.push(json!({"workId":id,"sourceRevision":revision(&work["revision"])?.to_string(),"recipe":recipe}));
            }
            Some("image") => {
                for source in view.components(id)? {
                    if matches!(
                        source["attachment"]["role"].as_str(),
                        Some("attachment" | "source")
                    ) {
                        continue;
                    }
                    self.assets
                        .push(files::generated(view, media, work, &source, recipe)?);
                    self.components
                        .push(json!({"assetId":source["assetId"],"workId":id,
                        "sourceRevision":source["checksumSha256"],"recipe":recipe}));
                }
            }
            _ => {
                return Err(unsupported(
                    "This preview recipe requires another processor. Upload a prepared preview instead.",
                ));
            }
        }
        Ok(())
    }
}

pub(super) fn append(
    view: &impl Editor,
    media: &impl Media,
    d: &Value,
    target: &Value,
    work: &Value,
    recipe: &Value,
    out: &mut Prepared,
) -> Result<()> {
    let id = identifier(text(&work["workId"])?)?;
    let previous = list(&d["previews"])?
        .iter()
        .find(|r| r["target"]["id"] == id);
    let relationship = if let Some(r) = previous {
        identifier(text(&r["id"])?)?.to_owned()
    } else {
        fingerprint(&json!([d["id"], id, "preview"]))
    };
    let choices = uploads(d, id)?;
    let mut parts = Parts::default();
    if !choices.is_empty() {
        for choice in choices {
            parts.add(view, media, choice)?;
        }
    } else if let Some(r) = previous
        && recipe.is_null()
        && reusable(r, id, revision(&work["revision"])?)?
    {
        return reuse(media, r, target, out);
    } else if d["settings"]["preview"] == "generated" {
        let default;
        let recipe = if recipe.is_null() {
            default = json!({"kind":"image","maxWidth":d["settings"]["previewMaxWidth"],"watermark":d["settings"]["previewWatermark"]});
            &default
        } else {
            recipe
        };
        parts.generate(view, media, work, &relationship, recipe)?;
    }
    if parts.assets.is_empty() && parts.body.as_ref().is_none_or(Vec::is_empty) {
        return Ok(());
    }
    let mut ids = HashSet::new();
    for asset in &parts.assets {
        if !ids.insert(text(&asset["id"])?) {
            return Err(Error::RevisionConflict.into());
        }
    }
    let mut output = json!({"schemaVersion":1,"subject":target,"kind":"preview","relationshipId":relationship,"assets":parts.assets});
    if let Some(body) = parts.body {
        output["body"] = Value::Array(body);
    }
    let output = finish(output);
    out.relationships.push(json!({"id":relationship,"target":target,"revision":1,"components":parts.components,"representationIds":[output["id"]]}));
    out.outputs.push(output);
    Ok(())
}
