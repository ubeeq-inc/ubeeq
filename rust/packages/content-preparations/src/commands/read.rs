//! Projections used by the editor. Neither suggestions nor membership
//! summaries confer authority to attach, change or publish anything.
use super::{
    Editor, Error, Record, Result, Value, access, begin, conflict, error, get, identifier,
    inference, json, list, objects, revision, scoped, text,
};
use std::collections::HashSet;

/// Complete ordered snapshots in the editor's scope. Membership order is the
/// direct editable sequence, not the flattened list of resolved descendants.
pub trait Catalogue: Editor {
    fn works(&self) -> super::super::Result<Vec<Value>>;
    fn collections(&self) -> super::super::Result<Vec<Value>>;
    fn member_ids(&self, collection_id: &str) -> super::super::Result<Vec<String>>;
}

fn base(name: &str) -> String {
    let lower = objects::stem(name).to_lowercase();
    let separator = |c| matches!(c, '-' | '_' | ' ');
    let suffix = lower.trim_end_matches(|c: char| c.is_ascii_digit());
    let root = if suffix.len() != lower.len() {
        suffix.strip_suffix(separator).unwrap_or(suffix)
    } else {
        suffix
    };
    if let Some((prefix, word)) = root.rsplit_once(separator)
        && matches!(
            word,
            "preview"
                | "watermarked"
                | "thumb"
                | "thumbnail"
                | "sample"
                | "cover"
                | "original"
                | "full"
        )
    {
        return prefix.to_owned();
    }
    lower
}

pub fn suggestions(items: &[Value]) -> Result<Vec<Value>> {
    let stems = items
        .iter()
        .map(|item| {
            item["filename"]
                .as_str()
                .ok_or(Error::InvalidInput)
                .map(base)
        })
        .collect::<super::super::Result<Vec<_>>>()?;
    let mut pairs = vec![];
    for (index, item) in items.iter().enumerate() {
        let filename = item["filename"]
            .as_str()
            .ok_or(Error::InvalidInput)?
            .to_lowercase();
        if ["preview", "watermarked", "thumb", "sample"]
            .iter()
            .any(|word| filename.contains(word))
        {
            let ids = items
                .iter()
                .zip(&stems)
                .filter(|(v, s)| {
                    v["id"] != item["id"] && v["role"] == "original" && **s == stems[index]
                })
                .map(|(v, _)| &v["id"])
                .collect::<Vec<_>>();
            pairs.push(json!({"objectId":item["id"],"candidateIds":ids}));
        }
    }
    Ok(pairs)
}

pub fn detail(view: &impl Editor, id: &str) -> Result<Value> {
    let draft = get(view, id)?;
    let items = list(&draft["objects"])?;
    Ok(
        json!({"draft":draft,"inference":inference(&draft["entry"],items),"pairSuggestions":suggestions(items)?}),
    )
}

pub fn standalone_images(view: &impl Catalogue) -> Result<Value> {
    access(view, false)?;
    let mut used = HashSet::new();
    for c in view.collections()?.iter().filter(|c| {
        scoped(view, c) && !matches!(c["status"].as_str(), Some("archived" | "deleted"))
    }) {
        used.extend(view.member_ids(identifier(text(&c["collectionId"])?)?)?);
    }
    let mut ids = vec![];
    for w in view
        .works()?
        .iter()
        .filter(|w| scoped(view, w) && w["kind"] == "image")
    {
        let id = identifier(text(&w["workId"])?)?;
        if !used.contains(id) {
            ids.push(id.to_owned());
        }
    }
    Ok(json!({"workIds":ids}))
}

pub fn collection_choices(view: &impl Catalogue) -> Result<Value> {
    access(view, false)?;
    match view.authorize(view.actor(), true) {
        Err(Error::AccessDenied) => return Ok(json!({"items":[]})),
        value => value?,
    }
    let mut items = vec![];
    for c in view.collections()?.iter().filter(|c| {
        scoped(view, c)
            && c["deletedAt"].is_null()
            && c["archivedAt"].is_null()
            && !matches!(c["status"].as_str(), Some("archived" | "deleted"))
            && c["managementState"] != "archived"
    }) {
        let id = identifier(text(&c["collectionId"])?)?;
        let mut item = json!({"id":id,"collectionId":id,"title":c["title"].as_str().ok_or(Error::InvalidInput)?,"type":text(&c["type"])?,
            "revision":revision(c.get("revision").unwrap_or(&Value::from(0)))?,"workIds":view.member_ids(id)?});
        if let Some(ids) = c.get("volumeIds") {
            item["volumeIds"] = ids.clone();
        }
        items.push(item);
    }
    Ok(json!({"items":items}))
}

fn unavailable() -> super::Failure {
    error(404, "not_found", "Content unavailable.")
}

fn collection(view: &impl Catalogue, id: &str, d: &Value) -> Result<Value> {
    if let Err(e) = view.authorize(view.actor(), true) {
        return Err(if matches!(e, Error::AccessDenied) {
            error(403, "access_denied", "Collection access denied.")
        } else {
            e.into()
        });
    }
    let row = view
        .read(Record::Collection, id)?
        .filter(|r| scoped(view, r) && r["collectionId"] == id)
        .ok_or_else(unavailable)?;
    let mut ids = view.member_ids(id)?;
    if let Some(additions) = d["changes"].get("additions") {
        for key in list(additions)? {
            ids.push(identifier(text(key)?)?.to_owned());
        }
    }
    let mut seen = HashSet::new();
    let mut items = vec![];
    for key in ids.iter().filter(|key| seen.insert(*key)) {
        if let Some(work) = view.read(Record::Work, identifier(key)?)?
            && scoped(view, &work)
        {
            if work["workId"] != *key {
                return Err(conflict());
            }
            items.push(json!({"id":key,"title":work["title"]}));
        }
    }
    let mut children = vec![];
    for child in view.collections()?.iter().filter(|c| {
        scoped(view, c)
            && c["volumeIds"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == id))
    }) {
        children.push(
            json!({"id":child["collectionId"],"title":child["title"],"type":child["type"],
            "revision":revision(child.get("revision").unwrap_or(&Value::from(0)))?}),
        );
    }
    Ok(
        json!({"items":items,"children":children,"revision":revision(row.get("revision").unwrap_or(&Value::from(0)))?}),
    )
}

pub fn contents(view: &impl Catalogue, id: &str) -> Result<Value> {
    let draft = get(view, id)?;
    let reference = &draft["entry"]["target"];
    if reference.is_null() {
        return Ok(json!({"items":[]}));
    }
    let key = identifier(text(&reference["id"])?)?;
    if reference["kind"] == "collection" {
        return collection(view, key, &draft);
    }
    if reference["kind"] != "work" {
        return Err(unavailable());
    }
    let work = view
        .read(Record::Work, key)?
        .filter(|row| scoped(view, row) && row["workId"] == key)
        .ok_or_else(unavailable)?;
    let body = work["body"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let length = body
        .iter()
        .map(|v| {
            v["text"]
                .as_str()
                .or_else(|| v["quote"].as_str())
                .unwrap_or_default()
                .encode_utf16()
                .count()
        })
        .sum::<usize>()
        + body.len().saturating_sub(1);
    let mut items = vec![];
    for asset in begin::checked_components(view, key)? {
        let fields = &asset["attachment"];
        let title = [&asset["originalFilename"], &fields["altText"]]
            .into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
            .unwrap_or("Content component");
        let mut row = json!({"id":asset["assetId"],"title":title});
        for name in ["caption", "altText"] {
            if let Some(value) = fields.get(name) {
                row[name] = value.clone();
            }
        }
        items.push(row);
    }
    Ok(
        json!({"workKind":work["kind"],"textLength":length,"items":items,"revision":revision(&work["revision"])?}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_never_turn_supporting_files_into_originals() {
        let input = json!([
            {"id":"a","filename":"Cover-full.png","role":"original"},
            {"id":"b","filename":"cover Sample-42.jpeg","role":"preview"},
            {"id":"c","filename":"cover.png","role":"attachment"},
            {"id":"d","filename":"cover-photo_thumb_002.jpg","role":"excluded"},
            {"id":"e","filename":"","role":"original"}
        ]);
        assert_eq!(
            suggestions(input.as_array().unwrap()).unwrap(),
            vec![
                json!({"objectId":"b","candidateIds":["a"]}),
                json!({"objectId":"d","candidateIds":[]})
            ]
        );
    }

    #[test]
    fn filenames_only_match_complete_suffixes() {
        for (name, expected) in [
            ("Studio.Original.a.png", "studio.original.a"),
            ("Watermarked.png", "watermarked"),
            ("Studio-thumbnail_1.png", "studio"),
            ("Studio-preview-3b.jpg", "studio-preview-3b"),
            ("Studio_FULL-08.png", "studio"),
            ("A B-Preview33", "a b"),
            ("A B-Preview-", "a b-preview-"),
        ] {
            assert_eq!(base(name), expected);
        }
    }
}
