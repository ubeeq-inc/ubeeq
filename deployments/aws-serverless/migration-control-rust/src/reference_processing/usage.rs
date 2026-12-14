//! The reference host uses the unmetered quota port. Its local settlement is a
//! durable fact in the effect transaction. External quota hosts need their own
//! acknowledgement before marking a settlement delivered.
use super::*;
use crate::reference_jobs::usage::{
    SETTLEMENT, host, matches_scope, processing_receipt, reservation, verify_reservation,
};
impl ProcessingWorker {
    pub(super) async fn reserve(&self, asset: &mut Value, job: &Value) -> Result<(), Failure> {
        let now = timestamp(OffsetDateTime::now_utc())?;
        let mut row = reservation(asset, job, &now)?;
        let prior = self.read("hostRecords", field(&row, "id")?).await?;
        let rev = revision(asset)?;
        let mut actions = vec![
            self.queue.guard(job, OffsetDateTime::now_utc())?,
            self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?,
        ];
        if let Some(previous) = &prior {
            verify_reservation(previous, &row)?;
            if previous["value"]["state"] == "recorded" {
                if asset["status"] == "ready" {
                    return Ok(());
                }
                return Err("Processing reservation already recorded".into());
            }
            row["createdAt"] = previous["createdAt"].clone();
            row["revision"] = json!(revision(previous)? + 1);
        }
        actions.push(self.put(
            "hostRecords",
            &row,
            prior.as_ref().map(revision).transpose()?,
        )?);
        actions.push(self.fence("hostRecords").await?);
        if asset["status"] == "pending" {
            asset["status"] = json!("processing");
            asset["revision"] = json!(rev + 1);
            asset["updatedAt"] = json!(now);
            actions.push(self.put("assets", asset, Some(rev))?);
            actions.push(self.fence("assets").await?);
        } else {
            actions.push(self.check(&pk("assets", field(asset, "id")?), "record", Some(rev))?);
        }
        self.commit(actions).await
    }

    async fn append_settlement(
        &self,
        actions: &mut Vec<TransactWriteItem>,
        record: Value,
    ) -> Result<(), Failure> {
        let id = field(&record, "id")?;
        if let Some(prior) = self.read("hostRecords", id).await? {
            if !matches_scope(&prior, &record) || prior["value"] != record["value"] {
                return Err("Usage settlement intent conflicts".into());
            }
            actions.push(self.check(&pk("hostRecords", id), "record", Some(revision(&prior)?))?);
        } else {
            actions.push(self.put("hostRecords", &record, None)?);
        }
        Ok(())
    }

    pub(super) async fn record_storage(
        &self,
        actions: &mut Vec<TransactWriteItem>,
        asset: &Value,
        object: &Value,
        now: &str,
    ) -> Result<(), Failure> {
        let owner = field(asset, "creatorId")?;
        let observed = field(object, "writtenAt")?;
        let bytes = object["byteLength"]
            .as_u64()
            .ok_or("Missing storage usage")?;
        let name = field(object, "key")?
            .rsplit('/')
            .next()
            .and_then(|name| name.strip_prefix("output-"))
            .ok_or("Missing owned output identity")?;
        let key = format!("physical-object:owned-object-{name}");
        let value = json!({"state":"settled","input":{"creatorId":owner,"operation":"asset.rendition",
            "storageBytesDelta":bytes,"idempotencyKey":key,"observedAt":observed},
            "fingerprint":json!([owner,"asset.rendition",key,0,bytes,0,observed]).to_string()});
        self.append_settlement(actions, host(asset, SETTLEMENT, &key, value, now)?)
            .await
    }

    pub(super) async fn settle(
        &self,
        actions: &mut Vec<TransactWriteItem>,
        asset: &Value,
        job: &Value,
        units: u64,
        now: &str,
    ) -> Result<(), Failure> {
        let expected = reservation(asset, job, now)?;
        let id = field(&expected, "id")?;
        let mut row = self
            .read("hostRecords", id)
            .await?
            .ok_or("Missing processing reservation")?;
        verify_reservation(&row, &expected)?;
        let rev = revision(&row)?;
        if row["value"]["state"] == "pending" {
            row["value"]["state"] = json!("recorded");
            row["updatedAt"] = json!(now);
            row["revision"] = json!(rev + 1);
            actions.push(self.put("hostRecords", &row, Some(rev))?);
        } else {
            actions.push(self.check(&pk("hostRecords", id), "record", Some(rev))?);
        }
        self.append_settlement(actions, processing_receipt(asset, &row, units, now)?)
            .await?;
        actions.push(self.fence("hostRecords").await?);
        actions.push(self.check("__ubeeq_repository_snapshot#global-v2", "fence", None)?);
        Ok(())
    }
}
