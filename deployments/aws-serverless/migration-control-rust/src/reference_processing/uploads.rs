use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;

fn hash(v: Value) -> String {
    Sha256::digest(v.to_string())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn provider_object(intent: &Value, bucket: &str) -> Result<Value, Failure> {
    let provider = &intent["provider"];
    let mut object = intent["object"].clone();
    object["bucket"] = json!(bucket);
    let decoded: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(field(provider, "uploadId")?)?)?;
    let checksum = field(&object, "checksum")?;
    if decoded != object
        || provider["object"] != object
        || intent["accounting"]["state"] != "reserved"
        || provider["expiresAt"] != intent["expiresAt"]
        || checksum.len() != 64
        || !checksum
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Invalid signed upload identity".into());
    }
    for part in [field(intent, "creatorId")?, field(intent, "uploadId")?] {
        if matches!(part, "." | "..")
            || part.contains(['/', '%', '\\'])
            || part.chars().any(char::is_control)
        {
            return Err("Invalid upload scope".into());
        }
    }
    Ok(object)
}

enum Observation {
    Seal(Value),
    Original(Value),
}

impl ProcessingWorker {
    // A 404 alone is never a closure proof. The conditional empty version
    // remains current so a late browser PUT cannot recreate the original.
    async fn observe_upload(&self, mut object: Value) -> Result<Observation, Failure> {
        let key = field(&object, "key")?.to_owned();
        let seal_hash = hash(json!([
            self.bucket,
            key,
            object["byteLength"],
            object["checksum"],
            object["contentType"],
            "private"
        ]));
        let empty = Sha256::digest([]);
        let empty_hex: String = empty.iter().map(|b| format!("{b:02x}")).collect();
        let empty64 = STANDARD.encode(empty);
        for attempt in 0..3 {
            let head = match self
                .s3
                .head_object()
                .bucket(&self.bucket)
                .key(&key)
                .checksum_mode(aws_sdk_s3::types::ChecksumMode::Enabled)
                .send()
                .await
            {
                Ok(head) => head,
                Err(e)
                    if attempt < 2
                        && e.raw_response().is_some_and(|r| r.status().as_u16() == 404) =>
                {
                    let put = self
                        .s3
                        .put_object()
                        .bucket(&self.bucket)
                        .key(&key)
                        .if_none_match("*")
                        .content_length(0)
                        .content_type("application/octet-stream")
                        .checksum_sha256(&empty64)
                        .metadata("ubeeq-upload-seal", &seal_hash)
                        .metadata("scope", "private")
                        .metadata("checksum", &empty_hex)
                        .metadata("bytelength", "0")
                        .body(aws_sdk_s3::primitives::ByteStream::from_static(b""))
                        .send()
                        .await;
                    if let Err(e) = put
                        && e.raw_response().is_some_and(|r| r.status().as_u16() == 403)
                    {
                        return Err(e.into());
                    }
                    // Re-read after success, collision, or an uncertain write.
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let version = head
                .version_id()
                .filter(|v| !v.is_empty() && *v != "null")
                .ok_or("Unversioned upload")?;
            let written = head.last_modified().ok_or("Missing upload timestamp")?;
            let at = timestamp(
                OffsetDateTime::from_unix_timestamp(written.secs())?
                    .replace_nanosecond(written.subsec_nanos())?,
            )?;
            let meta = head.metadata().ok_or("Missing upload metadata")?;
            if meta.get("scope").map(String::as_str) != Some("private") {
                return Err("Invalid upload scope".into());
            }
            if let Some(marker) = meta.get("ubeeq-upload-seal") {
                if marker != &seal_hash
                    || head.content_length() != Some(0)
                    || head.content_type() != Some("application/octet-stream")
                    || head.checksum_sha256() != Some(&empty64)
                {
                    return Err("Invalid storage seal".into());
                }
                let proof = hash(json!([self.bucket, key, version, seal_hash]));
                return Ok(Observation::Seal(
                    json!({"state":"sealed","proofId":proof,"closedAt":at,
                    "retainedFence":{"bucket":self.bucket,"key":key,"versionId":version,"contentType":"application/octet-stream",
                    "byteLength":0,"checksum":empty_hex,"scope":"private","writtenAt":at}}),
                ));
            }
            let checksum = field(&object, "checksum")?;
            let binary = (0..64)
                .step_by(2)
                .map(|i| u8::from_str_radix(&checksum[i..i + 2], 16))
                .collect::<Result<Vec<_>, _>>()?;
            if head.checksum_sha256() != Some(&STANDARD.encode(binary))
                || head.content_length() != object["byteLength"].as_i64()
                || head.content_type() != object["contentType"].as_str()
                || meta.get("checksum").map(String::as_str) != Some(checksum)
                || meta.get("bytelength") != Some(&object["byteLength"].to_string())
            {
                return Err("Unverified original".into());
            }
            object["versionId"] = json!(version);
            object["writtenAt"] = json!(at);
            return Ok(Observation::Original(object));
        }
        Err("Upload outcome requires reconciliation".into())
    }

    async fn migration_guard(&self, creator: &str) -> Result<TransactWriteItem, Failure> {
        let marker = "__ubeeq_repository_snapshot#moderationHolds";
        let guard = match self.raw(marker, "fence").await? {
            None => self.check(marker, "fence", None)?,
            Some(record) => {
                let version = record
                    .get("version")
                    .and_then(|v| v.as_s().ok())
                    .filter(|s| !s.is_empty())
                    .ok_or("Invalid hold fence")?;
                let check = ConditionCheck::builder()
                    .table_name(&self.table)
                    .set_key(Some(key(marker, "fence")))
                    .condition_expression("#version = :version")
                    .expression_attribute_names("#version", "version")
                    .expression_attribute_values(":version", AttributeValue::S(version.clone()))
                    .build()?;
                TransactWriteItem::builder().condition_check(check).build()
            }
        };
        let mut cursor = None;
        loop {
            let page = self
                .db
                .scan()
                .table_name(&self.table)
                .consistent_read(true)
                .filter_expression("begins_with(pk, :prefix) AND sk = :record")
                .expression_attribute_values(
                    ":prefix",
                    AttributeValue::S("moderationHolds#".into()),
                )
                .expression_attribute_values(":record", AttributeValue::S("record".into()))
                .set_exclusive_start_key(cursor)
                .send()
                .await?;
            for mut item in page.items.unwrap_or_default() {
                let hold = document(item.remove("value").ok_or("Invalid hold")?)?;
                if hold["instanceId"] == self.instance
                    && hold["homeCellId"] == self.cell
                    && hold["subjectId"] == creator
                    && hold["state"] == "active"
                    && field(&hold, "reason")?.starts_with("migration:")
                {
                    return Err("Migration in progress".into());
                }
            }
            cursor = page.last_evaluated_key;
            if cursor.as_ref().is_none_or(HashMap::is_empty) {
                return Ok(guard);
            }
        }
    }

    async fn recover_original(&self, mut row: Value, object: Value) -> Result<bool, Failure> {
        let intent = &row["value"];
        let creator = field(intent, "creatorId")?;
        let work_id = field(intent, "workId")?;
        let upload = field(intent, "uploadId")?;
        let asset_id = field(intent, "assetId")?;
        let key = field(&intent["accounting"], "key")?;
        let bytes = &object["byteLength"];
        let observed = &object["writtenAt"];
        let at = timestamp(OffsetDateTime::now_utc())?;
        let namespace = "runtime-usage-settlement";
        let receipt_id = hash(json!([self.instance, namespace, creator, key]));
        let mut receipt = json!({"id":receipt_id,"namespace":namespace,"scopeId":creator,"key":key,
            "value":{"state":"settled","input":{"creatorId":creator,"operation":"upload.original",
            "idempotencyKey":key,"storageBytesDelta":bytes,"observedAt":observed},
            "fingerprint":json!([creator,"upload.original",key,0,bytes,0,observed]).to_string()}});
        stamp(&mut receipt, &row, &at);
        let work = self.read("works", work_id).await?;
        let completion = json!({"checksum":object["checksum"],"byteLength":bytes});
        let mut actions = vec![
            self.put("hostRecords", &receipt, None)?,
            self.check(
                &pk("works", work_id),
                "record",
                work.as_ref().map(revision).transpose()?,
            )?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
            self.fence("hostRecords").await?,
            self.migration_guard(creator).await?,
        ];
        let writable = work.as_ref().is_some_and(|w| {
            w["id"] == work_id
                && w["instanceId"] == self.instance
                && w["homeCellId"] == self.cell
                && w["creatorId"] == creator
                && w["status"] != "deleted"
        }) && intent.get("completion").is_none_or(|c| c == &completion);
        if writable {
            let owner = self
                .read("creators", creator)
                .await?
                .ok_or("Missing upload owner")?;
            if owner["id"] != creator
                || owner["homeCellId"] != self.cell
                || owner["instanceId"] != self.instance
            {
                return Err("Invalid upload owner".into());
            }
            actions.push(self.check(
                &pk("creators", creator),
                "record",
                Some(revision(&owner)?),
            )?);
            let mut asset = json!({"id":asset_id,"creatorId":creator,"workId":work_id,"mimeType":object["contentType"],"checksum":object["checksum"],
                "objectVersion":object["versionId"],"status":"pending","storage":object,"uploadId":upload});
            let mut evidence = json!({"id":format!("upload-evidence-{upload}"),"subjectType":"asset","subjectId":asset_id,
                "source":"reference.upload","payload":completion});
            let mut audit = json!({"id":format!("upload-audit-{upload}"),"action":"asset.upload_completed","actorId":field(intent,"actorId")?,
                "subjectId":asset_id,"payload":{"workId":work_id,"uploadId":upload}});
            for (repo, record) in [
                ("assets", &mut asset),
                ("moderationEvidence", &mut evidence),
                ("auditEvents", &mut audit),
            ] {
                stamp(record, &owner, &at);
                actions.push(self.put(repo, record, None)?);
            }
            actions.push(self.fence("assets").await?);
            row["value"]["completion"] = completion;
            row["value"]["phase"] = json!("completed");
            row["value"]["completedAt"] = json!(at);
            if row["value"]["correlationId"].is_null() {
                row["value"]["correlationId"] = row["id"].clone();
            }
        } else {
            row["value"]["phase"] = json!("retained");
            row["value"]["queueState"] = json!("none");
            row["value"]["seal"] = json!({"state":"completed","object":object});
        }
        row["value"]["usageIntentId"] = json!(receipt_id);
        row["value"]["completedObject"] = object;
        let prior = revision(&row)?;
        row["revision"] = json!(prior + 1);
        row["updatedAt"] = json!(at);
        actions.push(self.put("hostRecords", &row, Some(prior))?);
        self.commit(actions).await?;
        // The committed pending row is the outbox if notification fails.
        if writable {
            self.notify_completed(row).await?;
        }
        Ok(true)
    }

    // The API has already authorized the actor and matched the request.
    // Only reconcile the exact scoped revision the caller observed.
    pub async fn recover_upload_retry(&self, snapshot: &Value) -> Result<Value, Failure> {
        let id = field(snapshot, "id")?;
        let row = self
            .read("hostRecords", id)
            .await?
            .ok_or("Missing upload")?;
        if row != *snapshot
            || row["instanceId"] != self.instance
            || row["homeCellId"] != self.cell
            || row["namespace"] != "runtime-upload"
            || !matches!(
                row["value"]["phase"].as_str(),
                Some("issued" | "prepared" | "closing")
            )
        {
            return Err("Upload changed during recovery".into());
        }
        Box::pin(self.recover_expired(id, row)).await?;
        let saved = self
            .read("hostRecords", id)
            .await?
            .ok_or("Missing recovered upload")?;
        for key in [
            "id",
            "namespace",
            "key",
            "scopeId",
            "instanceId",
            "homeCellId",
        ] {
            if saved[key] != snapshot[key] {
                return Err("Recovered upload scope changed".into());
            }
        }
        for key in [
            "uploadId",
            "actorId",
            "creatorId",
            "workId",
            "requestHash",
            "assetId",
            "provider",
        ] {
            if saved["value"][key] != snapshot["value"][key] {
                return Err("Recovered upload identity changed".into());
            }
        }
        if !matches!(
            saved["value"]["phase"].as_str(),
            Some("completed" | "sealed" | "retained")
        ) {
            return Err("Unconfirmed upload outcome".into());
        }
        Ok(saved)
    }

    // Initiation returns a signed URL only after persisting the provider
    // receipt. A revision check on that same row makes closure and issuance
    // mutually exclusive. Issued objects require independent S3 evidence.
    pub(super) async fn recover_expired(&self, id: &str, mut row: Value) -> Result<bool, Failure> {
        let intent = &row["value"];
        let now = OffsetDateTime::now_utc();
        let issued = intent["phase"] != "prepared";
        if (!issued && (intent.get("provider").is_some() || intent.get("completion").is_some()))
            || intent.get("completedObject").is_some()
            || intent.get("usageIntentId").is_some()
            || intent.get("seal").is_some()
            || intent.get("closureIntentId").is_some()
            || intent.get("jobId").is_some()
            || OffsetDateTime::parse(field(intent, "expiresAt")?, &Rfc3339)? > now
        {
            return Ok(false);
        }
        let creator = field(intent, "creatorId")?;
        let upload = field(intent, "uploadId")?;
        let expected = &intent["expected"];
        let bytes = expected["byteLength"]
            .as_u64()
            .filter(|n| *n <= 9_007_199_254_740_991)
            .ok_or("Invalid upload length")?;
        let mut canonical = expected.clone();
        canonical.sort_all_objects();
        let identity = hash(json!([self.instance, upload]));
        let key = format!("upload-original:{identity}");
        if row["id"] != id
            || row["key"] != upload
            || row["scopeId"] != creator
            || id
                != format!(
                    "upload-{}",
                    hash(json!([self.instance, "runtime-upload", upload]))
                )
            || intent["schemaVersion"] != 1
            || intent["assetId"] != format!("asset-{identity}")
            || intent["requestHash"] != hash(json!([field(intent, "workId")?, creator, canonical]))
            || intent["queueState"] != "pending"
            || intent["accounting"]["key"] != key
            || !matches!(
                intent["accounting"]["state"].as_str(),
                Some("pending" | "reserved")
            )
            || intent["object"]["bucket"] != self.cell
            || intent["object"]["key"]
                != format!("cells/{}/creators/{creator}/uploads/{upload}", self.cell)
            || intent["object"]["scope"] != "private"
            || intent["object"]["byteLength"] != bytes
            || intent["object"]["contentType"] != field(expected, "mimeType")?
            || intent["object"]["checksum"] != expected["checksum"]
        {
            return Err("Invalid expired upload evidence".into());
        }
        let at = timestamp(now)?;
        let creator = creator.to_owned();
        let seal = if issued {
            let object = provider_object(intent, &self.bucket)?;
            if intent["phase"] == "issued" {
                let prior = revision(&row)?;
                row["revision"] = json!(prior + 1);
                row["updatedAt"] = json!(at);
                row["value"]["phase"] = json!("closing");
                row["value"]["closingAt"] = json!(at);
                self.commit(vec![
                    self.put("hostRecords", &row, Some(prior))?,
                    self.fence("hostRecords").await?,
                    self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
                    self.migration_guard(&creator).await?,
                ])
                .await?;
            } else {
                OffsetDateTime::parse(field(intent, "closingAt")?, &Rfc3339)?;
                self.migration_guard(&creator).await?;
            }
            match Box::pin(self.observe_upload(object)).await? {
                Observation::Seal(seal) => seal,
                Observation::Original(original) => {
                    return Box::pin(self.recover_original(row, original)).await;
                }
            }
        } else {
            json!({"state":"sealed","closedAt":at,"proofId":hash(json!([id,"never-issued",at]))})
        };
        let proof = field(&seal, "proofId")?;
        let observed = field(&seal, "closedAt")?;
        let namespace = "runtime-storage-closure";
        let closure_id = format!(
            "storage-close-{}",
            hash(json!([namespace, self.instance, creator, key]))
        );
        let input = json!({"creatorId":creator,"operation":"upload.original","idempotencyKey":key,
            "reservedBytes":bytes,"proofId":proof,"observedAt":observed});
        let fingerprint =
            json!([creator, "upload.original", key, bytes, proof, observed]).to_string();
        // The reference host is unmetered. No external quota call is pending.
        let mut closure = json!({"id":closure_id,"namespace":namespace,"scopeId":creator,"key":key,
            "value":{"input":input,"fingerprint":fingerprint,"state":"closed"}});
        stamp(&mut closure, &row, &at);
        let prior = revision(&row)?;
        row["revision"] = json!(prior + 1);
        row["updatedAt"] = json!(at);
        let value = &mut row["value"];
        value["phase"] = json!("sealed");
        if !issued {
            value["closingAt"] = json!(at);
        }
        value["queueState"] = json!("none");
        value["seal"] = seal;
        value["closureIntentId"] = json!(closure_id);
        self.commit(vec![
            self.put("hostRecords", &row, Some(prior))?,
            self.put("hostRecords", &closure, None)?,
            self.migration_guard(&creator).await?,
            self.fence("hostRecords").await?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
        ])
        .await?;
        Ok(true)
    }
}
