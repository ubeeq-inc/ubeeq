use super::*;
use icu_normalizer::DecomposingNormalizer;

pub(super) fn slug(title: &str, base: &str, id: &str) -> String {
    let lower = title.to_lowercase();
    let normalized = if base == "work" {
        DecomposingNormalizer::new_nfkd().normalize(&lower)
    } else {
        lower.as_str().into()
    };
    let mut stem = String::new();
    let mut hyphen = false;
    for c in normalized.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if hyphen && !stem.is_empty() {
                stem.push('-');
            }
            stem.push(c);
            hyphen = false;
        } else {
            hyphen = true
        }
    }
    stem.truncate(140);
    if stem.is_empty() {
        stem.push_str(base)
    }
    format!("{stem}-{}", &id[..8])
}

fn title(snapshot: &Value, original: &Value) -> Result<String> {
    let raw = if snapshot["arrangement"] == "work" {
        text(&snapshot["title"])?
    } else if let Some(s) = original["title"].as_str().filter(|s| !s.is_empty()) {
        s
    } else {
        let filename = text(&original["filename"])?;
        filename
            .rsplit_once('.')
            .filter(|(_, end)| !end.is_empty())
            .map_or(filename, |(stem, _)| stem)
    };
    let units = raw.encode_utf16().take(300).collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| InvalidInput)
}

pub(super) struct Assembly<'a, T> {
    view: &'a T,
    work: Value,
    assets: Option<Vec<Value>>,
    snapshot: &'a Value,
    at: &'a str,
    writes: &'a mut Vec<Write>,
}
impl<'a, T: View> Assembly<'a, T> {
    pub(super) fn open(
        view: &'a T,
        snapshot: &'a Value,
        progress: &Value,
        id: &str,
        original: &Value,
        at: &'a str,
        writes: &'a mut Vec<Write>,
    ) -> Result<Self> {
        let work = match view.read(Record::Work, id)? {
            Some(row) => row,
            None => {
                let title = title(snapshot, original)?;
                let slug = slug(&title, "work", id);
                view.require_available_slug(id, &slug)?;
                let value = json!({"workId":id,"tenantId":snapshot["tenantId"],"creatorId":snapshot["creatorId"],"kind":text(&original["media"])?,
                    "title":title,"slug":slug,"slugHistory":[slug],"tags":[],"contentRating":"general","aiDisclosure":"none","heavyTopics":[],
                    "status":"draft","origin":{"type":"local"},"revision":1,"createdAt":at,"updatedAt":at});
                writes.push(Write::CreateWork {
                    work: value.clone(),
                });
                value
            }
        };
        require_draft(view, &work, id)?;
        if let Some(expected) = list(&progress["units"])?
            .iter()
            .find(|u| u["kind"] == "work" && u["id"] == id)
        {
            require(expected["revision"] == work["revision"])?;
        }
        let mut this = Self {
            view,
            work,
            assets: None,
            snapshot,
            at,
            writes,
        };
        if snapshot["arrangement"] == "work"
            && this.work["title"] != snapshot["title"]
            && this.work["contentPreparationMetadata"].is_null()
        {
            let mut next = this.work.clone();
            next["title"] = snapshot["title"].clone();
            this.revise(next)?;
        }
        if !original["sourceFileId"].is_null() {
            this.attach(original)?;
        } else if original["provenance"] == "authored" {
            this.author(original)?;
        }
        Ok(this)
    }

    fn revise(&mut self, mut next: Value) -> Result<()> {
        let previous_revision = revision(&self.work["revision"])?;
        next["revision"] = json!(next_revision(&self.work["revision"])?);
        next["updatedAt"] = json!(self.at);
        self.writes.push(Write::ReviseWork {
            work: next.clone(),
            previous_revision,
        });
        self.work = next;
        Ok(())
    }

    fn author(&mut self, original: &Value) -> Result<()> {
        let mut next = self.work.clone();
        if next["body"].is_null() {
            next["body"] = json!([])
        }
        let body = next["body"].as_array_mut().ok_or(InvalidInput)?;
        let id = text(&original["id"])?;
        if body.iter().any(|block| block["blockId"] == id) {
            return Ok(());
        }
        if let Some(blocks) = original["body"].as_array().filter(|a| !a.is_empty()) {
            for (index, block) in blocks.iter().enumerate() {
                let mut value = block.as_object().ok_or(InvalidInput)?.clone();
                value.insert(
                    "blockId".into(),
                    if index == 0 {
                        json!(id)
                    } else {
                        json!(format!("{id}-{index}"))
                    },
                );
                body.push(Value::Object(value));
            }
        } else {
            let mut block = json!({"blockId":id,"type":"paragraph"});
            if let Some(value) = original.get("text") {
                block["text"] = value.clone();
            }
            body.push(block);
        }
        self.revise(next)
    }

    pub(super) fn attach(&mut self, item: &Value) -> Result<()> {
        let id = item["sourceFileId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(Error::ContentHeld)?;
        let file = self
            .view
            .read(Record::SourceFile, id)?
            .ok_or(Error::ContentHeld)?;
        if file["fileId"] != id
            || file["creatorId"] != self.view.scope().creator
            || file
                .get("tenantId")
                .is_some_and(|t| t != self.view.scope().tenant)
            || file["uploadState"] != "ready"
            || !matches!(file["restricted"], Value::Null | Value::Bool(false))
            || !file["checksumSha256"].is_null() && file["checksumSha256"] != item["checksum"]
        {
            return Err(Error::ContentHeld);
        }
        let work_id = text(&self.work["workId"])?;
        let asset_id = fingerprint(&json!([work_id, id]))[..40].to_owned();
        if self.assets.is_none() {
            self.assets = Some(self.view.assets(work_id)?)
        }
        let assets = self.assets.as_mut().ok_or(InvalidInput)?;
        if let Some(existing) = assets.iter().find(|a| a["assetId"] == asset_id) {
            require(
                scoped(self.view, existing)
                    && existing["metadata"]["sourceFileId"] == id
                    && existing["storage"]["objectKey"] == file["storageKey"]
                    && existing["checksumSha256"] == item["checksum"],
            )?;
            return Ok(());
        }
        let asset = source_asset(self.view, self.snapshot, item, &file, &asset_id, self.at)?;
        let mut next = self.work.clone();
        let role = match text(&item["role"])? {
            "original" => {
                let originals = list(&self.snapshot["objects"])?
                    .iter()
                    .filter(|o| o["role"] == "original")
                    .collect::<Vec<_>>();
                if self.snapshot["arrangement"] == "work" && originals.len() > 1 {
                    next["kind"] = json!(if originals.iter().all(|o| o["media"] == "image") {
                        "gallery"
                    } else {
                        "mixed"
                    });
                }
                if next["primaryAssetId"].is_null() {
                    next["primaryAssetId"] = json!(asset_id);
                    "primary"
                } else {
                    "content"
                }
            }
            "cover" => {
                if asset["kind"] == "image" {
                    next["primaryAssetId"] = json!(asset_id)
                }
                "primary"
            }
            "attachment" => "attachment",
            _ => return Err(InvalidInput),
        };
        let previous_revision = revision(&self.work["revision"])?;
        next["revision"] = json!(next_revision(&self.work["revision"])?);
        next["updatedAt"] = json!(self.at);
        let attachment =
            json!({"workId":work_id,"assetId":asset_id,"role":role,"position":assets.len()});
        self.writes.push(Write::Attach {
            work: next.clone(),
            previous_revision,
            asset: asset.clone(),
            attachment,
        });
        if item["role"] == "original" {
            self.writes.push(Write::RecordImageCompatibility {
                work: next.clone(),
                asset: asset.clone(),
                actor_id: text(&self.snapshot["actorId"])?.to_owned(),
            });
        }
        assets.push(asset);
        self.work = next;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Value> {
        let metadata = &self.snapshot["settings"]["metadata"];
        if !metadata.is_null() {
            let digest = fingerprint(metadata);
            if self.work["contentPreparationMetadata"]["fingerprint"] != digest {
                let mut next = self.view.metadata(&self.work, metadata)?;
                require(
                    scoped(self.view, &next)
                        && next["workId"] == self.work["workId"]
                        && next["status"] == "draft",
                )?;
                next["contentPreparationMetadata"] =
                    json!({"workflowId":self.snapshot["id"],"fingerprint":digest});
                self.revise(next)?;
            }
        }
        Ok(
            json!({"kind":"work","id":self.work["workId"],"revision":revision(&self.work["revision"])?}),
        )
    }
}

pub(super) fn require_draft(view: &impl View, work: &Value, id: &str) -> Result<()> {
    require(
        scoped(view, work)
            && work["workId"] == id
            && work["status"] == "draft"
            && work["deletedAt"].is_null()
            && work["archivedAt"].is_null()
            && work["managementState"] != "archived",
    )
}

// Saving a draft and applying reviewed changes must agree on storage,
// provenance, metadata and identity for the same verified source.
pub(super) fn source_asset(
    view: &impl View,
    draft: &Value,
    item: &Value,
    file: &Value,
    asset_id: &str,
    at: &str,
) -> Result<Value> {
    let id = text(&file["fileId"])?;
    let kind = file["sourceKind"]
        .as_str()
        .filter(|k| matches!(*k, "image" | "video" | "audio"))
        .unwrap_or("document");
    let mut metadata = if file["metadata"].is_null() {
        json!({})
    } else {
        file["metadata"].clone()
    };
    if !metadata.is_object() {
        return Err(InvalidInput);
    }
    metadata["sourceFileId"] = json!(id);
    metadata["contentWorkflowId"] = draft["id"].clone();
    let mut asset = json!({"assetId":asset_id,"tenantId":view.scope().tenant,"creatorId":view.scope().creator,
            "kind":kind,"status":"ready","mimeType":text(&file["mimeType"])?,"originalFilename":text(&file["originalFilename"])?,
            "sizeBytes":revision(&file["sizeBytes"])?,"storage":{"mode":"hosted","objectKey":text(&file["storageKey"])?},
            "metadata":metadata,"createdAt":at,"updatedAt":at});
    if let Some(checksum) = item.get("checksum") {
        asset["checksumSha256"] = checksum.clone()
    }
    Ok(asset)
}
