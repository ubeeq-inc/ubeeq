//! Attach each original and its selected supporting files, in intake order.
//! The physical key and content identity come from trusted storage records.
use super::*;

#[derive(Debug, PartialEq)]
pub struct Attachment {
    pub asset: Value,
    pub attachment: Value,
    /// Only an original needs the host's compatibility projection.
    /// Use this intermediate Work and the saved actor, in the same commit.
    pub compatibility_work: Option<Value>,
}

fn held(primary: bool) -> Error {
    Error {
        status: 409,
        code: "content_held",
        message: if primary {
            "The staged original is unavailable or changed."
        } else {
            "A supporting file is unavailable."
        },
    }
}

fn source<'a>(
    scope: Scope<'_>,
    object: &Value,
    input: &'a WorkInput<'_>,
    original: bool,
) -> Result<&'a Value> {
    let id = object["sourceFileId"]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or_else(|| held(original))?;
    let file = input
        .files
        .get(id)
        .ok_or_else(damaged)?
        .as_ref()
        .ok_or_else(|| held(original))?;
    if file["fileId"] != id
        || file["creatorId"] != scope.creator
        || file.get("tenantId").is_some_and(|v| v != scope.tenant)
        || file["uploadState"] != "ready"
        || !matches!(file.get("restricted"), None | Some(Value::Bool(false)))
        || !file["checksumSha256"].is_null() && file["checksumSha256"] != object["checksum"]
        || !input.prefixes.iter().any(|prefix| {
            prefix.ends_with('/') && file["storageKey"] == format!("{prefix}{id}/source")
        })
    {
        return Err(held(original));
    }
    Ok(file)
}

impl Child<'_> {
    fn sources(&self) -> Result<Vec<&Value>> {
        let mut sources = Vec::new();
        if !self.original["sourceFileId"].is_null() {
            sources.push(self.original)
        }
        let single = self.single()?;
        let id = self.work_id().ok_or_else(damaged)?;
        for item in self.parent.snapshot()["objects"]
            .as_array()
            .ok_or_else(damaged)?
        {
            if children::supports(item, self.original, id, single) {
                sources.push(item)
            }
        }
        Ok(sources)
    }
    pub fn file_ids(&self) -> Result<BTreeSet<String>> {
        if self.reference.is_some() {
            return Ok(BTreeSet::new());
        }
        self.sources()?
            .into_iter()
            .map(|o| {
                o["sourceFileId"]
                    .as_str()
                    .filter(|s| valid_id(s))
                    .map(str::to_owned)
                    .ok_or_else(|| held(o["role"] == "original"))
            })
            .collect()
    }
    pub(super) fn attachments(
        &self,
        input: &WorkInput<'_>,
        work: &mut Value,
        now: &str,
    ) -> Result<Vec<Attachment>> {
        let id = self.work_id().ok_or_else(damaged)?;
        let mut known = BTreeSet::new();
        for asset in input.assets {
            let asset_id = asset["assetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(damaged)?;
            if asset["tenantId"] != self.scope.tenant
                || asset["creatorId"] != self.scope.creator
                || asset.get("workId").is_some_and(|w| w != id)
                || !known.insert(asset_id.to_owned())
            {
                return Err(damaged());
            }
        }
        let snapshot = self.parent.snapshot();
        let mut writes = Vec::new();
        for item in self.sources()? {
            let original = item["role"] == "original";
            let file = source(self.scope, item, input, original)?;
            let asset_id = fingerprint(&json!([id, file["fileId"]]))[..40].to_owned();
            let position = known.len();
            if !known.insert(asset_id.clone()) {
                if let Some(prior) = input.assets.iter().find(|a| a["assetId"] == asset_id)
                    && (prior["storage"]["objectKey"] != file["storageKey"]
                        || prior["metadata"]["sourceFileId"] != file["fileId"]
                        || prior["checksumSha256"] != item["checksum"]
                        || prior["status"] != "ready")
                {
                    return Err(held(original));
                }
                continue;
            }
            let kind = file["sourceKind"]
                .as_str()
                .filter(|s| matches!(*s, "image" | "audio" | "video"))
                .unwrap_or("document");
            let mut metadata = match file.get("metadata") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                _ => return Err(damaged()),
            };
            metadata["sourceFileId"] = file["fileId"].clone();
            metadata["contentWorkflowId"] = snapshot["id"].clone();
            let mut asset = json!({"assetId":asset_id,"tenantId":self.scope.tenant,"creatorId":self.scope.creator,
                "kind":kind,"status":"ready","storage":{"mode":"hosted","objectKey":file["storageKey"]},
                "metadata":metadata,"createdAt":now,"updatedAt":now});
            for field in ["mimeType", "originalFilename", "sizeBytes"] {
                if let Some(v) = file.get(field) {
                    asset[field] = v.clone()
                }
            }
            if let Some(checksum) = item.get("checksum") {
                asset["checksumSha256"] = checksum.clone()
            }
            let role = if original {
                if snapshot["arrangement"] == "work" && !self.single()? {
                    let gallery = snapshot["objects"]
                        .as_array()
                        .ok_or_else(damaged)?
                        .iter()
                        .filter(|o| o["role"] == "original")
                        .all(|o| o["media"] == "image");
                    work["kind"] = json!(if gallery { "gallery" } else { "mixed" });
                }
                if work["primaryAssetId"].as_str().is_none_or(str::is_empty) {
                    work["primaryAssetId"] = json!(asset_id);
                    "primary"
                } else {
                    "content"
                }
            } else if item["role"] == "cover" {
                if kind == "image" {
                    work["primaryAssetId"] = json!(asset_id)
                }
                "primary"
            } else {
                "attachment"
            };
            assembly::advance(work, now)?;
            let attachment =
                json!({"workId":id,"assetId":asset_id,"role":role,"position":position});
            writes.push(Attachment {
                asset,
                attachment,
                compatibility_work: original.then(|| work.clone()),
            });
        }
        Ok(writes)
    }
}
