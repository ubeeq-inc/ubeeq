//! Bind the exact publication URL, step, delivery method and template.
//! Project the authored document separately from the frozen private blocks.
use super::{
    Documents, Prepared, Result, Staged, Value, announcement, conflict, json, list, text,
    unavailable,
};
use announcement::preview::project;
use std::collections::HashSet;

pub(super) fn link(origin: &str, creator: &Value, target: &str) -> Result<String> {
    let base = origin.strip_suffix('/').unwrap_or(origin);
    let authority = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .ok_or_else(unavailable)?;
    if authority.is_empty()
        || authority.starts_with('/')
        || authority.contains(['@', '?', '#', '\\'])
        || authority
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(unavailable());
    }
    Ok(format!(
        "{base}/creators/{}/{target}",
        announcement::encode(text(&creator["slug"])?)
    ))
}

pub(super) struct Destination<'a> {
    pub rules: &'a Value,
    pub creator: &'a Value,
    pub step: &'static str,
    pub works: &'a [String],
    pub destination: &'a Value,
    pub url: &'a str,
    pub staged: &'a Staged,
}

fn private(v: &Value) -> bool {
    match v {
        Value::Object(row) => row.iter().any(|(k, v)| {
            matches!(
                k.as_str(),
                "receipt"
                    | "mediaKey"
                    | "imageVersions"
                    | "sourceMediaKey"
                    | "storageKey"
                    | "privateKey"
                    | "objectKey"
                    | "providerData"
                    | "privateReceipt"
            ) || private(v)
        }),
        Value::Array(rows) => rows.iter().any(private),
        _ => false,
    }
}

fn safe(blocks: &[Value]) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    blocks
        .iter()
        .map(|block| {
            if !seen.insert(text(&block["id"])?) {
                return Err(conflict());
            }
            let value = if matches!(text(&block["type"])?, "image" | "file") {
                project(block, &["id", "type", "alt", "filename", "caption"])
            } else {
                block.clone()
            };
            if private(&value) {
                return Err(unavailable());
            }
            Ok(value)
        })
        .collect()
}

impl Destination<'_> {
    pub fn render(&self, host: &impl Documents, record: &mut Prepared) -> Result<Value> {
        let trigger = &record.release["announcementTrigger"];
        let selected = if self.step == "initial" {
            trigger
        } else {
            &trigger["followUp"]
        };
        let id = text(&self.destination["communityDestinationId"])?;
        let count = self.works.len();
        let draft = &record.draft;
        let total = list(&draft["units"])?
            .iter()
            .filter(|r| r["kind"] == "work")
            .count();
        let link = json!({"url":self.url,"publishedWorkCount":count});
        let spec = json!({
            "template":selected["template"],"links":{"primary":link,"native":link},
            "platform":self.destination["binding"]["provider"],"destinationKey":self.destination["destinationKey"],
            "values":{"collection.title":draft["title"],"collection.description":"","creator.name":self.creator["name"],
              "primaryLink.url":self.url,"primaryLink.label":"View content","release.newWorkCount":count,"release.totalPublishedWorkCount":total}
        });
        let mut blocks = host.render(&spec)?;
        if blocks
            .iter()
            .any(|b| private(b) || matches!(b["type"].as_str(), Some("image" | "file" | "video")))
        {
            return Err(unavailable());
        }
        blocks.extend_from_slice(&self.staged.blocks);
        let document = json!({"version":1,"blocks":blocks});
        let content=host.parse(&json!({"title":draft["title"],"document":document,"url":self.url,"format":"recommended"}),self.works)?;
        if content["document"]["version"] != 1
            || !content["text"].is_string()
            || content["format"] != "recommended"
        {
            return Err(unavailable());
        }
        host.validate(&content, &[self.destination], self.rules)?;
        let parts = safe(list(&content["document"]["blocks"])?)?;
        let frozen = host.for_destination(&content["document"], id)?;
        if frozen["version"] != 1 {
            return Err(unavailable());
        }
        let mut media = Vec::new();
        let mut files = Vec::new();
        let mut images = Vec::new();
        for item in list(&frozen["blocks"])? {
            match item["type"].as_str() {
                Some("image") => {
                    let mut image = project(item, &["id", "caption"]);
                    image["altText"] = json!(item["alt"].as_str().unwrap_or(""));
                    images.push(image);
                }
                Some("file") => {
                    let mut file = project(item, &["id", "mime"]);
                    file["filename"] = json!(item["filename"].as_str().unwrap_or("Attachment"));
                    if let Some(bytes) = item.get("sizeBytes") {
                        file["bytes"] = bytes.clone();
                    }
                    files.push(file);
                }
                Some("video") => (),
                _ => continue,
            }
            media.push(item);
        }
        if media.len() != self.staged.blocks.len()
            || media.iter().zip(&self.staged.blocks).any(|(a, b)| {
                a["id"] != b["id"] || a["type"] != b["type"] || a["mediaKey"] != b["mediaKey"]
            })
        {
            return Err(conflict());
        }
        let preview = json!({"step":self.step,"destinationId":id,"label":self.destination["displayName"],
            "document":{"version":1,"blocks":parts},"text":content["text"],"url":self.url,"timing":selected["timing"],
            "images":images,"files":files,"representationId":format!("announcement-{}-{id}",self.step)});
        if private(&preview) {
            return Err(unavailable());
        }
        record.release["announcementMedia"][self.step][id] = json!(media);
        record.release["announcementMediaFiles"]
            .as_array_mut()
            .ok_or_else(unavailable)?
            .extend_from_slice(&self.staged.files);
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_query_fragments_and_controls_never_become_content_origins() {
        let creator = json!({"slug":"Creator/one"});
        for origin in [
            "",
            "file:///tmp",
            "https://",
            "https://trusted.test/?auth=private",
            "https://token@trusted.test/",
            "https://test.invalid#ref",
            "https://example.invalid\n",
        ] {
            assert!(link(origin, &creator, "works/example").is_err());
        }
        assert_eq!(
            link("https://example.invalid/", &creator, "works/example").unwrap(),
            "https://example.invalid/creators/Creator%2Fone/works/example"
        );
    }
    #[test]
    fn nested_media_evidence_cannot_leak_in_authored_content() {
        for kind in ["paragraph", "video", "link"] {
            assert!(
                safe(&[
                    json!({"id":"details","type":kind,"content":[{"asset":{"mediaKey":"private"}}]})
                ])
                .is_err()
            );
        }
        assert_eq!(safe(&[json!({"id":"sky","type":"image","alt":"View","mediaKey":"private","url":"internal","receipt":{}})]).unwrap(),
                   vec![json!({"id":"sky","type":"image","alt":"View"})]);
    }
}
