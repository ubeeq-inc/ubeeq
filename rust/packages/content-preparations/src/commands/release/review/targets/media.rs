//! A media choice is evaluated once per step, in source order. Only
//! private immutable receipts returned by the hosting application qualify.
use super::{
    Documents, Result, Staged, Step, Studio, Value, conflict, json, list, text, unavailable,
    wrong_home,
};
use std::collections::HashSet;

fn render_text(host: &dyn Documents, template: &Value, values: &Value) -> Result<Value> {
    if !template.is_string() {
        return Err(unavailable());
    }
    let spec = json!({"template":{"blocks":[{"id":"template-text","type":"paragraph","text":template}]},"values":values});
    let blocks = host.render(&spec)?;
    match blocks.as_slice() {
        [one] if one["type"] == "paragraph" && one["text"].is_string() => Ok(one["text"].clone()),
        _ => Err(unavailable()),
    }
}

pub(super) fn render(
    host: &dyn Documents,
    choice: &Value,
    draft: &Value,
    creator: &Value,
    count: usize,
) -> Result<Value> {
    let values = json!({"collection.title":draft["title"],"creator.name":creator["name"],"release.newWorkCount":count});
    let interpolate = |asset: &mut Value| -> Result<()> {
        asset["altText"] = render_text(host, &asset["altText"], &values)?;
        if asset["caption"].as_str().is_some_and(|v| !v.is_empty()) {
            asset["caption"] = render_text(host, &asset["caption"], &values)?;
        }
        Ok(())
    };
    let mut selected = choice.clone();
    match choice["mode"].as_str() {
        Some("none") => (),
        Some("cover") => interpolate(&mut selected)?,
        Some("managed_previews") => {
            let assets = selected["assets"]
                .as_array_mut()
                .filter(|v| (1..=50).contains(&v.len()))
                .ok_or_else(unavailable)?;
            let mut ids = HashSet::new();
            for asset in assets {
                interpolate(asset)?;
                if !ids.insert(text(&asset["assetId"])?.to_owned()) {
                    return Err(conflict());
                }
                if asset["caption"] == "" {
                    asset
                        .as_object_mut()
                        .ok_or_else(unavailable)?
                        .remove("caption");
                }
            }
        }
        _ => return Err(unavailable()),
    }
    Ok(selected)
}

pub(super) fn verify(
    view: &impl Studio,
    step: &Step,
    staged: &Staged,
    works: &[String],
) -> Result<bool> {
    let assets = match step.media["mode"].as_str() {
        Some("none") => &[][..],
        Some("cover") => std::slice::from_ref(&step.media),
        Some("managed_previews") => list(&step.media["assets"])?,
        _ => return Err(unavailable()),
    };
    let mut files = HashSet::new();
    for file in &staged.files {
        if wrong_home(view, file) || !files.insert(text(&file["mediaKey"])?) {
            return Err(conflict());
        }
    }
    if staged.blocks.len() != assets.len() {
        return Err(conflict());
    }
    let mut referenced = HashSet::new();
    for (block, asset) in staged.blocks.iter().zip(assets) {
        let key = text(&block["mediaKey"])?;
        if wrong_home(view, block)
            || block["type"] != "image"
            || (step.media["mode"] == "managed_previews"
                && (asset["assetId"] != block["sourceAssetId"]
                    || block
                        .get("sourceWorkId")
                        .is_some_and(|work| !works.iter().any(|id| work == id))))
            || (asset["altText"] != "" && block["alt"] != asset["altText"])
            || block["caption"] != asset["caption"]
        {
            return Err(conflict());
        }
        referenced.insert(key);
    }
    if !files.is_subset(&referenced) {
        return Err(conflict());
    }
    Ok(files == referenced)
}
