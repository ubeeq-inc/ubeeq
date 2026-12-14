mod usage;
use std::collections::HashMap;

use crate::{
    lifecycle::{Failure, timestamp},
    reference_jobs::{JobOutcome, JobQueue, failed_asset, processing_job_id, public_job},
    reference_media::{copy_rendition, plan_rendition, verify_source},
    store::{attribute, document},
};
use aws_sdk_dynamodb::{
    Client,
    types::{AttributeValue, ConditionCheck, Put, TransactWriteItem},
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

type Item = HashMap<String, AttributeValue>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notification {
    id: String,
    cell_id: String,
    #[serde(rename = "type")]
    kind: String,
}

pub struct ProcessingWorker {
    db: Client,
    s3: aws_sdk_s3::Client,
    queue: JobQueue,
    sqs: aws_sdk_sqs::Client,
    queue_url: String,
    table: String,
    bucket: String,
    instance: String,
    cell: String,
}

use crate::reference_jobs::usage::{field, revision, stamp};
fn pk(repository: &str, id: &str) -> String {
    format!("{repository}#{id}")
}

fn key(pk: &str, sk: &str) -> Item {
    HashMap::from([
        ("pk".into(), AttributeValue::S(pk.into())),
        ("sk".into(), AttributeValue::S(sk.into())),
    ])
}

impl ProcessingWorker {
    pub fn new(
        config: &aws_config::SdkConfig,
        table: String,
        cell: String,
        instance: String,
        bucket: String,
        queue_url: String,
    ) -> Self {
        let db = Client::new(config);
        Self {
            queue: JobQueue::new(db.clone(), table.clone(), cell.clone(), instance.clone()),
            sqs: aws_sdk_sqs::Client::new(config),
            s3: aws_sdk_s3::Client::new(config),
            db,
            table,
            cell,
            instance,
            bucket,
            queue_url,
        }
    }

    pub async fn run_next(&self, worker: &str, actor: &str) -> Result<Option<Value>, Failure> {
        if self.repair_upload_notifications().await.is_err() {
            eprintln!("Upload processing notification repair deferred");
        }
        let Some(lease) = self.run(worker, None, Some(actor)).await? else {
            return Ok(None);
        };
        let job_id = field(&lease, "id")?;
        let asset_id = field(&lease["payload"], "assetId")?;
        let job = self
            .read("durableJobs", job_id)
            .await?
            .filter(|job| {
                job["id"] == job_id && job["cellId"] == self.cell && job["state"] == "completed"
            })
            .ok_or("The processing job did not complete")?;
        let asset = self
            .read("assets", asset_id)
            .await?
            .filter(|asset| {
                asset["id"] == asset_id
                    && asset["instanceId"] == self.instance
                    && asset["homeCellId"] == self.cell
                    && asset["status"] == "ready"
            })
            .ok_or("The processed asset is unavailable")?;
        Ok(Some(json!({"job":public_job(job),"asset":asset})))
    }

    pub async fn recover_one(&self, worker: &str) -> Result<(), Failure> {
        self.run(worker, None, None).await.map(|_| ())
    }

    pub async fn run_notification(&self, worker: &str, body: &str) -> Result<(), Failure> {
        self.run(worker, Some(body), None).await.map(|_| ())
    }

    async fn raw(&self, pk: &str, sk: &str) -> Result<Option<Item>, Failure> {
        Ok(self
            .db
            .get_item()
            .table_name(&self.table)
            .set_key(Some(key(pk, sk)))
            .consistent_read(true)
            .send()
            .await?
            .item)
    }

    async fn read(&self, repository: &str, id: &str) -> Result<Option<Value>, Failure> {
        self.raw(&pk(repository, id), "record")
            .await?
            .and_then(|mut row| row.remove("value"))
            .map(document)
            .transpose()
    }

    fn check(&self, pk: &str, sk: &str, rev: Option<u64>) -> Result<TransactWriteItem, Failure> {
        let mut check = ConditionCheck::builder()
            .table_name(&self.table)
            .set_key(Some(key(pk, sk)));
        check = if let Some(rev) = rev {
            check
                .condition_expression("#rev = :rev")
                .expression_attribute_names("#rev", "revision")
                .expression_attribute_values(":rev", AttributeValue::N(rev.to_string()))
        } else {
            check.condition_expression("attribute_not_exists(pk)")
        };
        Ok(TransactWriteItem::builder()
            .condition_check(check.build()?)
            .build())
    }

    fn put(
        &self,
        repository: &str,
        record: &Value,
        prior: Option<u64>,
    ) -> Result<TransactWriteItem, Failure> {
        let id = field(record, "id")?;
        let mut item = key(&pk(repository, id), "record");
        item.extend([
            ("repository".into(), AttributeValue::S(repository.into())),
            ("id".into(), AttributeValue::S(id.into())),
            (
                "revision".into(),
                AttributeValue::N(revision(record)?.to_string()),
            ),
            ("value".into(), attribute(record)),
        ]);
        let mut put = Put::builder().table_name(&self.table).set_item(Some(item));
        put = if let Some(prior) = prior {
            put.condition_expression("#rev = :rev")
                .expression_attribute_names("#rev", "revision")
                .expression_attribute_values(":rev", AttributeValue::N(prior.to_string()))
        } else {
            put.condition_expression("attribute_not_exists(pk)")
        };
        Ok(TransactWriteItem::builder().put(put.build()?).build())
    }

    async fn fence(&self, repository: &str) -> Result<TransactWriteItem, Failure> {
        let pk = format!("__ubeeq_repository_snapshot#{repository}");
        let prior = self.raw(&pk, "fence").await?;
        let mut item = key(&pk, "fence");
        item.insert(
            "version".into(),
            AttributeValue::S(Uuid::new_v4().to_string()),
        );
        let mut put = Put::builder().table_name(&self.table).set_item(Some(item));
        put = if let Some(prior) = prior {
            put.condition_expression("#version = :version")
                .expression_attribute_names("#version", "version")
                .expression_attribute_values(
                    ":version",
                    prior
                        .get("version")
                        .filter(|value| value.as_s().is_ok())
                        .ok_or("Invalid repository fence")?
                        .clone(),
                )
        } else {
            put.condition_expression("attribute_not_exists(pk)")
        };
        Ok(TransactWriteItem::builder().put(put.build()?).build())
    }

    async fn commit(&self, actions: Vec<TransactWriteItem>) -> Result<(), Failure> {
        self.db
            .transact_write_items()
            .set_transact_items(Some(actions))
            .send()
            .await?;
        Ok(())
    }

    async fn process(&self, lease: &Value, actor: Option<&str>) -> Result<(), Failure> {
        let asset_id = field(&lease["payload"], "assetId")?;
        let mut asset = self
            .read("assets", asset_id)
            .await?
            .ok_or("Processing asset is missing")?;
        if asset["id"] != asset_id
            || asset["instanceId"] != self.instance
            || asset["homeCellId"] != self.cell
        {
            return Err("Processing asset is outside the worker cell".into());
        }
        if !matches!(
            asset["status"].as_str(),
            Some("ready" | "pending" | "processing")
        ) {
            return Err("Processing asset needs explicit recovery".into());
        }
        self.reserve(&mut asset, lease).await?;
        let original_revision = revision(&asset)?;
        if asset["status"] == "ready" {
            let mut actions = vec![
                self.queue
                    .finish(lease, JobOutcome::Completed, OffsetDateTime::now_utc())?,
                self.check(&pk("assets", asset_id), "record", Some(original_revision))?,
            ];
            self.settle(
                &mut actions,
                &asset,
                lease,
                1,
                &timestamp(OffsetDateTime::now_utc())?,
            )
            .await?;
            return self.commit(actions).await;
        }
        let source = verify_source(&self.s3, &self.bucket, &self.cell, &asset).await?;
        let plan = plan_rendition(&asset, &source)?;
        let now = timestamp(OffsetDateTime::now_utc())?;
        let mut journal = if let Some(journal) = self.read("hostRecords", &plan.journal_id).await? {
            journal
        } else {
            let mut row = json!({"id":plan.journal_id,"namespace":"runtime-processed-outputs",
                "scopeId":asset["creatorId"],"key":plan.usage_key,"value":plan.journal});
            stamp(&mut row, &asset, &now);
            let actions = vec![
                self.put("hostRecords", &row, None)?,
                self.fence("hostRecords").await?,
                self.queue.guard(lease, OffsetDateTime::now_utc())?,
                self.check(&pk("assets", asset_id), "record", Some(original_revision))?,
                self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
            ];
            if let Err(error) = self.commit(actions).await {
                self.read("hostRecords", &plan.journal_id)
                    .await?
                    .ok_or(error)?
            } else {
                row
            }
        };
        if journal["instanceId"] != self.instance
            || journal["homeCellId"] != self.cell
            || journal["namespace"] != "runtime-processed-outputs"
            || journal["scopeId"] != asset["creatorId"]
            || journal["key"] != plan.usage_key
            || journal["value"]["fingerprint"] != plan.journal["fingerprint"]
            || journal["value"]["plan"] != plan.journal["plan"]
            || !journal["value"]["objects"].is_object()
        {
            return Err("Processed output journal requires reconciliation".into());
        }
        self.commit(vec![
            self.queue.guard(lease, OffsetDateTime::now_utc())?,
            self.check(&pk("assets", asset_id), "record", Some(original_revision))?,
        ])
        .await?;
        let primary = field(&journal["value"]["plan"], "primary")?.to_owned();
        let rendition = copy_rendition(
            &self.s3,
            &source,
            &plan,
            journal["value"]["objects"].get(&primary),
        )
        .await?;
        if journal["value"]["objects"]
            .get(&primary)
            .is_some_and(|saved| saved != &rendition)
        {
            return Err("Rendition version conflicts with its journal".into());
        }

        let now = timestamp(OffsetDateTime::now_utc())?;
        let journal_revision = revision(&journal)?;
        journal["value"]["objects"][&primary] = rendition.clone();
        journal["revision"] = json!(journal_revision + 1);
        journal["updatedAt"] = json!(now);
        // Persist the physical receipt independently of the asset publication.
        // A lease loss after S3 accepted the copy cannot undo storage usage.
        let mut physical = vec![
            self.put("hostRecords", &journal, Some(journal_revision))?,
            self.fence("hostRecords").await?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
        ];
        self.record_storage(&mut physical, &asset, &rendition, &now)
            .await?;
        self.commit(physical).await?;
        let original = asset["storage"].clone();
        asset["storage"] = rendition;
        asset["originalStorage"] = original;
        asset["deliveryMimeType"] = asset["mimeType"].clone();
        asset["processedRenditions"] = json!([]);
        asset["status"] = json!("ready");
        asset["revision"] = json!(original_revision + 1);
        asset["updatedAt"] = json!(now);
        let mut payload = source.metadata;
        payload["checksum"] = asset["checksum"].clone();
        payload["sourceVersionId"] = asset["objectVersion"].clone();
        payload["renditions"] = json!([source.lineage]);
        payload["outputLineage"] = json!([{"outputId":source.lineage["id"],"sourceVersionId":asset["objectVersion"],"role":"source"}]);
        let mut evidence = json!({"id":Uuid::new_v4().to_string(),"subjectType":"asset","subjectId":asset_id,
            "source":"local.processing","payload":payload});
        let mut usage = json!({"id":Uuid::new_v4().to_string(),"accountId":asset["creatorId"],
            "meter":"processing_units","quantity":1,"idempotencyKey":plan.usage_key});
        let mut audit = json!({"id":Uuid::new_v4().to_string(),"action":"asset.processing_completed","subjectId":asset_id,
            "payload":{"jobId":lease["id"],"sourceVersionId":asset["objectVersion"]}});
        if let Some(actor) = actor {
            audit["actorId"] = json!(actor);
        }
        for record in [&mut evidence, &mut usage, &mut audit] {
            stamp(record, &asset, &now);
        }
        let asset_fence = self.fence("assets").await?;
        let mut actions = vec![
            self.put("assets", &asset, Some(original_revision))?,
            self.check(
                &pk("hostRecords", &plan.journal_id),
                "record",
                Some(journal_revision + 1),
            )?,
            self.put("moderationEvidence", &evidence, None)?,
            self.put("usageEvents", &usage, None)?,
            self.put("auditEvents", &audit, None)?,
            asset_fence,
            self.queue
                .finish(lease, JobOutcome::Completed, OffsetDateTime::now_utc())?,
        ];
        self.settle(&mut actions, &asset, lease, 1, &now).await?;
        self.commit(actions).await
    }

    pub async fn repair_upload_notifications(&self) -> Result<(), Failure> {
        let mut cursor = None;
        let mut repaired = 0;
        loop {
            let page = self.db.query().table_name(&self.table)
                .index_name("repository-id-index")
                .key_condition_expression("#repository = :repository")
                .filter_expression("#value.#namespace = :namespace AND #value.#instance = :instance AND #value.#cell = :cell AND ((#value.#intent.#phase = :completed AND #value.#intent.#queue = :pending) OR (#value.#intent.#phase = :prepared AND #value.#intent.#expiry <= :now AND attribute_not_exists(#value.#intent.#provider)))")
                .expression_attribute_names("#repository","repository")
                .expression_attribute_names("#value","value")
                .expression_attribute_names("#namespace","namespace")
                .expression_attribute_names("#instance","instanceId")
                .expression_attribute_names("#cell","homeCellId")
                .expression_attribute_names("#intent","value")
                .expression_attribute_names("#phase","phase")
                .expression_attribute_names("#queue","queueState")
                .expression_attribute_names("#provider","provider")
                .expression_attribute_names("#expiry","expiresAt")
                .expression_attribute_values(":now",AttributeValue::S(timestamp(OffsetDateTime::now_utc())?))
                .expression_attribute_values(":prepared",AttributeValue::S("prepared".into()))
                .expression_attribute_values(":repository",AttributeValue::S("hostRecords".into()))
                .expression_attribute_values(":namespace",AttributeValue::S("runtime-upload".into()))
                .expression_attribute_values(":instance",AttributeValue::S(self.instance.clone()))
                .expression_attribute_values(":cell",AttributeValue::S(self.cell.clone()))
                .expression_attribute_values(":completed",AttributeValue::S("completed".into()))
                .expression_attribute_values(":pending",AttributeValue::S("pending".into()))
                .limit(100).set_exclusive_start_key(cursor).send().await?;
            for entry in page.items() {
                let Some(id) = entry.get("id").and_then(|value| value.as_s().ok()) else {
                    continue;
                };
                match self.repair_upload(id).await {
                    Ok(true) => repaired += 1,
                    Ok(false) => {}
                    Err(_) => eprintln!("Upload repair deferred"),
                }
                if repaired >= 25 {
                    return Ok(());
                }
            }
            cursor = page.last_evaluated_key;
            if cursor.as_ref().is_none_or(HashMap::is_empty) {
                return Ok(());
            }
        }
    }

    // Initiation returns a signed URL only after persisting the provider
    // receipt. A revision check on that same row makes closure and issuance
    // mutually exclusive. Issued objects require independent S3 evidence.
    async fn close_unissued(&self, id: &str, mut row: Value) -> Result<bool, Failure> {
        use sha2::{Digest, Sha256};
        use time::format_description::well_known::Rfc3339;
        let hash = |v: Value| {
            Sha256::digest(v.to_string())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let intent = &row["value"];
        let now = OffsetDateTime::now_utc();
        if intent["phase"] != "prepared"
            || intent.get("provider").is_some()
            || intent.get("completion").is_some()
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
            return Err("Invalid unissued upload evidence".into());
        }
        let at = timestamp(now)?;
        let proof = hash(json!([id, "never-issued", at]));
        let namespace = "runtime-storage-closure";
        let closure_id = format!(
            "storage-close-{}",
            hash(json!([namespace, self.instance, creator, key]))
        );
        let input = json!({"creatorId":creator,"operation":"upload.original","idempotencyKey":key,
            "reservedBytes":bytes,"proofId":proof,"observedAt":at});
        let fingerprint = json!([creator, "upload.original", key, bytes, proof, at]).to_string();
        // The reference host is unmetered. No external quota call is pending.
        let mut closure = json!({"id":closure_id,"namespace":namespace,"scopeId":creator,"key":key,
            "value":{"input":input,"fingerprint":fingerprint,"state":"closed"}});
        stamp(&mut closure, &row, &at);
        let prior = revision(&row)?;
        row["revision"] = json!(prior + 1);
        row["updatedAt"] = json!(at);
        let value = &mut row["value"];
        value["phase"] = json!("sealed");
        value["closingAt"] = json!(at);
        value["queueState"] = json!("none");
        value["seal"] = json!({"state":"sealed","closedAt":at,"proofId":proof});
        value["closureIntentId"] = json!(closure_id);
        self.commit(vec![
            self.put("hostRecords", &row, Some(prior))?,
            self.put("hostRecords", &closure, None)?,
            self.fence("hostRecords").await?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
        ])
        .await?;
        Ok(true)
    }

    async fn repair_upload(&self, id: &str) -> Result<bool, Failure> {
        let Some(mut row) = self.read("hostRecords", id).await? else {
            return Ok(false);
        };
        let intent = &row["value"];
        if row["namespace"] != "runtime-upload"
            || row["instanceId"] != self.instance
            || row["homeCellId"] != self.cell
        {
            return Ok(false);
        }
        if intent["phase"] == "prepared" {
            return self.close_unissued(id, row).await;
        }
        if intent["phase"] != "completed" || intent["queueState"] != "pending" {
            return Ok(false);
        }
        let asset_id = field(intent, "assetId")?;
        let version = field(&intent["completedObject"], "versionId")?;
        if row["scopeId"] != intent["creatorId"] || row["key"] != intent["uploadId"] {
            return Err("Invalid upload processing receipt".into());
        }
        let asset = self
            .read("assets", asset_id)
            .await?
            .ok_or("Missing upload asset")?;
        if asset["instanceId"] != self.instance
            || asset["homeCellId"] != self.cell
            || asset["creatorId"] != intent["creatorId"]
            || asset["workId"] != intent["workId"]
            || asset["objectVersion"] != version
        {
            return Err("Upload asset is outside its recorded scope".into());
        }
        let queue_key = format!("asset-process:{asset_id}:{version}");
        let job_id = processing_job_id(&self.cell, &queue_key);
        let job = match self.read("durableJobs", &job_id).await? {
            Some(job) => job,
            None => {
                let now = timestamp(OffsetDateTime::now_utc())?;
                let job = json!({"id":job_id,"type":"asset.process","cellId":self.cell,"payload":{"assetId":asset_id},
                    "idempotencyKey":queue_key,"state":"queued","attempt":0,"maxAttempts":3,"availableAt":now,
                    "revision":1,"createdAt":now,"updatedAt":now,"requestCorrelationId":intent["correlationId"]});
                let actions = vec![
                    self.put("durableJobs", &job, None)?,
                    self.check(&pk("assets", asset_id), "record", Some(revision(&asset)?))?,
                    self.check(&pk("hostRecords", id), "record", Some(revision(&row)?))?,
                ];
                if let Err(error) = self.commit(actions).await {
                    self.read("durableJobs", &job_id).await?.ok_or(error)?
                } else {
                    job
                }
            }
        };
        if job["id"] != job_id
            || job["cellId"] != self.cell
            || job["type"] != "asset.process"
            || job["payload"]["assetId"] != asset_id
            || job["idempotencyKey"] != queue_key
        {
            return Err("Invalid upload processing job".into());
        }
        if !matches!(
            job["state"].as_str(),
            Some("completed" | "cancelled" | "dead_lettered")
        ) {
            self.sqs
                .send_message()
                .queue_url(&self.queue_url)
                .message_body(
                    json!({"id":job_id,"type":"asset.process","cellId":self.cell}).to_string(),
                )
                .send()
                .await?;
        }
        let rev = revision(&row)?;
        row["value"]["queueState"] = json!("queued");
        row["value"]["jobId"] = json!(job_id);
        row["revision"] = json!(rev + 1);
        row["updatedAt"] = json!(timestamp(OffsetDateTime::now_utc())?);
        self.commit(vec![
            self.put("hostRecords", &row, Some(rev))?,
            self.fence("hostRecords").await?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
        ])
        .await?;
        Ok(true)
    }

    async fn run(
        &self,
        worker: &str,
        body: Option<&str>,
        actor: Option<&str>,
    ) -> Result<Option<Value>, Failure> {
        let notification = body.map(serde_json::from_str::<Notification>).transpose()?;
        let lease = match notification {
            Some(notification)
                if notification.cell_id == self.cell && notification.kind == "asset.process" =>
            {
                self.queue.lease_notified(&notification.id, worker).await?
            }
            Some(_) => return Err("SQS notification does not belong to this worker".into()),
            None => self.queue.lease(worker).await?,
        };
        let Some(lease) = lease else {
            return Ok(None);
        };
        if let Err(error) = self.process(&lease, actor).await {
            let now = OffsetDateTime::now_utc();
            let exhausted = lease["attempt"].as_u64() >= lease["maxAttempts"].as_u64();
            let retry = self.queue.finish(
                &lease,
                JobOutcome::Retry {
                    code: "processing_failed".into(),
                    message: "Asset processing could not be completed".into(),
                    at: now + Duration::seconds(1),
                },
                now,
            )?;
            let mut actions = vec![retry];
            if let Some(asset_id) = lease["payload"]["assetId"].as_str()
                && let Some(asset) = self.read("assets", asset_id).await?
                && asset["id"] == asset_id
                && asset["instanceId"] == self.instance
                && asset["homeCellId"] == self.cell
            {
                let updated_at = timestamp(now)?;
                let mut audit = json!({"id":Uuid::new_v4().to_string(),"action":"asset.processing_failed",
                    "subjectId":asset_id,"payload":{"jobId":lease["id"],"attempt":lease["attempt"],
                    "error":{"code":"processing_failed","message":"Asset processing could not be completed"}}});
                if let Some(actor) = actor {
                    audit["actorId"] = json!(actor);
                }
                stamp(&mut audit, &asset, &updated_at);
                actions.push(self.put("auditEvents", &audit, None)?);
                if exhausted
                    && let Some((failed, previous)) = failed_asset(asset.clone(), &updated_at)?
                {
                    actions.push(self.put("assets", &failed, Some(previous))?);
                    actions.push(self.fence("assets").await?);
                    self.settle(&mut actions, &asset, &lease, 0, &updated_at)
                        .await?;
                }
            }
            self.commit(actions).await?;
            if !exhausted {
                return Err(error);
            }
        }
        Ok(Some(lease))
    }
}
