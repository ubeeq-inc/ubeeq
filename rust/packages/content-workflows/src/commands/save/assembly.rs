//! Compute one private Work mutation without performing any storage I/O.
//! Guard the Work, alias inventory, ordered assets, all sources and actor
//! in the same conditional transaction as the child's receipt.
use super::*;
use icu_normalizer::DecomposingNormalizer;

pub struct WorkInput<'a> {
    /// A confirmed miss permits creation under the deterministic Work ID.
    pub work: Option<&'a Value>,
    /// Ordered, current canonical assets for this Work.
    pub assets: &'a [Value],
    /// Unavailable sources must be represented explicitly with None.
    pub files: BTreeMap<String, Option<Value>>,
    /// Exact private prefixes authorized by the storage adapter.
    pub prefixes: &'a [&'a str],
    /// Current and historical aliases of other live Works in the same scope.
    pub occupied: &'a BTreeSet<String>,
}

#[derive(Debug, PartialEq)]
pub struct WorkUpdate {
    pub previous_revision: Option<u64>,
    pub work: Value,
    pub attachments: Vec<Attachment>,
}

fn shorten(text: &str) -> String {
    let mut size = 0;
    text.chars()
        .take_while(|c| {
            size += c.len_utf16();
            size <= 300
        })
        .collect()
}

fn slug(title: &str, id: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for c in DecomposingNormalizer::new_nfkd()
        .normalize(&title.to_lowercase())
        .chars()
    {
        if !c.is_ascii_alphanumeric() {
            separator = !slug.is_empty();
            continue;
        }
        if separator {
            slug.push('-');
            separator = false
        }
        slug.push(c);
        if slug.len() >= 140 {
            break;
        }
    }
    slug.truncate(140);
    if slug.is_empty() {
        slug.push_str("work")
    }
    format!("{slug}-{}", &id[..8])
}

pub(super) fn advance(work: &mut Value, now: &str) -> Result<()> {
    let rev = revision(&work["revision"])
        .filter(|n| *n < MAX_REVISION)
        .ok_or_else(damaged)?;
    work["revision"] = json!(rev + 1);
    work["updatedAt"] = json!(now);
    Ok(())
}

fn append_body(work: &mut Value, original: &Value, now: &str) -> Result<()> {
    let id = original["id"].as_str().ok_or_else(damaged)?;
    if work["body"].is_null() {
        work["body"] = json!([])
    }
    let body = work["body"].as_array_mut().ok_or_else(damaged)?;
    if body.iter().any(|b| b["blockId"] == id) {
        return Ok(());
    }
    if let Some(blocks) = original["body"].as_array().filter(|a| !a.is_empty()) {
        for (index, block) in blocks.iter().enumerate() {
            if !block.is_object() {
                return Err(damaged());
            }
            let mut next = block.clone();
            next["blockId"] = if index == 0 {
                json!(id)
            } else {
                json!(format!("{id}-{index}"))
            };
            if body.iter().any(|b| b["blockId"] == next["blockId"]) {
                return Err(damaged());
            }
            body.push(next);
        }
    } else {
        let text = original["text"].as_str().ok_or_else(damaged)?;
        body.push(json!({"blockId":id,"type":"paragraph","text":text}));
    }
    advance(work, now)
}

impl Child<'_> {
    fn create(&self, id: &str, now: &str, occupied: &BTreeSet<String>) -> Result<Value> {
        let snapshot = self.parent.snapshot();
        let title = if snapshot["arrangement"] == "work" {
            snapshot["title"].as_str().ok_or_else(damaged)?
        } else if let Some(title) = self.original["title"].as_str().filter(|s| !s.is_empty()) {
            title
        } else {
            let name = self.original["filename"].as_str().ok_or_else(damaged)?;
            name.rsplit_once('.')
                .filter(|(_, ext)| !ext.is_empty())
                .map_or(name, |(stem, _)| stem)
        };
        let title = shorten(title);
        let alias = slug(&title, id);
        if occupied.contains(&alias) {
            return Err(Error {
                status: 409,
                code: "slug_conflict",
                message: "Work slug is already in use for this Creator.",
            });
        }
        Ok(
            json!({"workId":id,"tenantId":self.scope.tenant,"creatorId":self.scope.creator,
            "kind":self.original["media"],"title":title,"slug":alias,"slugHistory":[alias],"tags":[],
            "contentRating":"general","aiDisclosure":"none","heavyTopics":[],"status":"draft",
            "origin":{"type":"local"},"revision":1,"createdAt":now,"updatedAt":now}),
        )
    }

    fn checked_work(&self, id: &str, input: &WorkInput<'_>, now: &str) -> Result<Value> {
        let expected = self.current["units"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .find(|v| v["kind"] == "work" && v["id"] == id);
        let row = match input.work {
            Some(row) => {
                if row["tenantId"] != self.scope.tenant
                    || row["creatorId"] != self.scope.creator
                    || row["workId"] != id
                    || row["status"] != "draft"
                    || !row["archivedAt"].is_null()
                    || !row["deletedAt"].is_null()
                {
                    return Err(conflict(
                        "An assembled Work changed. Review it before continuing.",
                    ));
                }
                revision(&row["revision"]).ok_or_else(damaged)?;
                row.clone()
            }
            None if expected.is_none() && input.assets.is_empty() => {
                self.create(id, now, input.occupied)?
            }
            None => {
                return Err(conflict(
                    "A saved Work changed outside this preparation. Review its current contents.",
                ));
            }
        };
        if expected.is_some_and(|v| v["revision"] != row["revision"]) {
            return Err(conflict(
                "A saved Work changed outside this preparation. Review its current contents.",
            ));
        }
        Ok(row)
    }

    /// The metadata adapter is a pure, trusted host projection. It may
    /// update descriptive fields only. A saved setup cannot weaken safety.
    pub fn assemble(
        self,
        input: WorkInput<'_>,
        now: &str,
        metadata: impl FnOnce(&Value, &Value) -> Result<Value>,
    ) -> Result<ChildPlan> {
        if self.reference.is_some() || now.is_empty() {
            return Err(damaged());
        }
        let id = self.work_id().ok_or_else(damaged)?;
        let snapshot = self.parent.snapshot();
        let mut work = self.checked_work(id, &input, now)?;
        let previous_revision = input.work.and_then(|r| revision(&r["revision"]));
        if snapshot["arrangement"] == "work"
            && work["title"] != snapshot["title"]
            && work["contentPreparationMetadata"].is_null()
        {
            work["title"] = snapshot["title"].clone();
            advance(&mut work, now)?;
        }
        if self.original["sourceFileId"].is_null() && self.original["provenance"] == "authored" {
            append_body(&mut work, self.original, now)?;
        }
        let attachments = self.attachments(&input, &mut work, now)?;
        if let Some(settings) = snapshot["settings"]
            .get("metadata")
            .filter(|v| v.is_object())
        {
            let digest = fingerprint(settings);
            if work["contentPreparationMetadata"]["fingerprint"] != digest {
                let proposed = metadata(&work, settings)?;
                for (key, value) in proposed.as_object().ok_or_else(damaged)? {
                    if work.get(key) == Some(value) {
                        continue;
                    }
                    let allowed = match key.as_str() {
                        "title" | "description" => value.is_string(),
                        "tags" => value
                            .as_array()
                            .is_some_and(|tags| tags.iter().all(Value::is_string)),
                        "fieldMetadata" => value.is_object(),
                        "contentRating" => work[key] == "general" && value == "mature",
                        "aiDisclosure" => work[key] == "none" && value == "ai-generated",
                        _ => false,
                    };
                    if !allowed {
                        return Err(damaged());
                    }
                    work[key] = value.clone();
                }
                work["contentPreparationMetadata"] =
                    json!({"workflowId":snapshot["id"],"fingerprint":digest});
                advance(&mut work, now)?;
            }
        }
        let reference = json!({"kind":"work","id":id,"revision":work["revision"]});
        self.finish(
            &reference,
            Some(WorkUpdate {
                previous_revision,
                work,
                attachments,
            }),
            now,
        )
    }
}
