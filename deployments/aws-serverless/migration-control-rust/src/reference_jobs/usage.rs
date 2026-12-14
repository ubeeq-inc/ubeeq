//! Stored reservation and settlement identities for the unmetered reference host.
use super::*;
pub(crate) fn field<'a>(record: &'a Value, key: &str) -> Result<&'a str, Failure> {
    record[key]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("Missing processing field {key}").into())
}

pub(crate) fn revision(row: &Value) -> Result<u64, Failure> {
    row["revision"]
        .as_u64()
        .filter(|rev| (1..9_007_199_254_740_991).contains(rev))
        .ok_or_else(|| "Invalid processing record revision".into())
}

pub(crate) fn stamp(record: &mut Value, asset: &Value, now: &str) {
    for name in [
        "instanceId",
        "homeCellId",
        "dataHomeRegion",
        "dataHomeAssignedAt",
        "routingRevision",
    ] {
        record[name] = asset[name].clone();
    }
    record["revision"] = json!(1);
    record["createdAt"] = json!(now);
    record["updatedAt"] = json!(now);
}

use crate::reference_media::{evidence_hash, processing_key};

const RESERVATION: &str = "runtime-processing-reservation";
pub(crate) const SETTLEMENT: &str = "runtime-usage-settlement";

pub(crate) fn host(
    asset: &Value,
    namespace: &str,
    key: &str,
    value: Value,
    now: &str,
) -> Result<Value, Failure> {
    let owner = field(asset, "creatorId")?;
    let id = evidence_hash(&json!([field(asset, "instanceId")?, namespace, owner, key]));
    let mut record = json!({"id":id,"namespace":namespace,"scopeId":owner,"key":key,"value":value});
    stamp(&mut record, asset, now);
    Ok(record)
}

pub(crate) fn matches_scope(record: &Value, expected: &Value) -> bool {
    [
        "id",
        "instanceId",
        "homeCellId",
        "dataHomeRegion",
        "dataHomeAssignedAt",
        "routingRevision",
        "namespace",
        "scopeId",
        "key",
    ]
    .iter()
    .all(|key| record[*key] == expected[*key])
}

pub(crate) fn reservation(asset: &Value, job: &Value, now: &str) -> Result<Value, Failure> {
    let key = processing_key(asset)?;
    host(
        asset,
        RESERVATION,
        &key,
        json!({
            "input":{"creatorId":asset["creatorId"],"operation":"asset.process","processingCreditsDelta":1,"idempotencyKey":key},
            "assetId":asset["id"],"objectVersion":asset["objectVersion"],"jobId":job["id"],
            "leaseExpiresAt":job["leaseExpiresAt"],"state":"pending"
        }),
        now,
    )
}

pub(crate) fn verify_reservation(row: &Value, expected: &Value) -> Result<(), Failure> {
    if !matches_scope(row, expected)
        || !["assetId", "objectVersion", "jobId", "input"]
            .iter()
            .all(|key| row["value"][*key] == expected["value"][*key])
        || !matches!(row["value"]["state"].as_str(), Some("pending" | "recorded"))
    {
        return Err("Processing reservation intent conflicts".into());
    }
    Ok(())
}

pub(crate) fn processing_receipt(
    asset: &Value,
    row: &Value,
    units: u64,
    now: &str,
) -> Result<Value, Failure> {
    let key = field(row, "key")?;
    let owner = field(asset, "creatorId")?;
    let value = json!({"state":"settled","input":{"creatorId":owner,"operation":"asset.process",
            "processingCreditsUsed":units,"idempotencyKey":key},
            "fingerprint":json!([owner,"asset.process",key,units,0,0]).to_string()});
    host(asset, SETTLEMENT, key, value, now)
}

impl JobQueue {
    // A crash can leave a pending reservation on the last lease. Close it in
    // the same transaction as the terminal failure. If the worker never got
    // as far as reserving, assert absence instead of inventing an expense.
    pub(super) async fn close_expired_reservation(
        &self,
        actions: &mut Vec<TransactWriteItem>,
        asset: &Value,
        job: &Value,
        now: OffsetDateTime,
    ) -> Result<(), Failure> {
        let now = timestamp(now)?;
        let expected = reservation(asset, job, &now)?;
        let key = AttributeValue::S(format!("hostRecords#{}", field(&expected, "id")?));
        let item = self
            .client
            .get_item()
            .table_name(&self.table)
            .consistent_read(true)
            .key("pk", key.clone())
            .key("sk", AttributeValue::S("record".into()))
            .send()
            .await?
            .item;
        let Some(mut item) = item else {
            let absent = ConditionCheck::builder()
                .table_name(&self.table)
                .key("pk", key)
                .key("sk", AttributeValue::S("record".into()))
                .condition_expression("attribute_not_exists(pk)")
                .build()?;
            actions.push(TransactWriteItem::builder().condition_check(absent).build());
            return Ok(());
        };
        let mut row = document(item.remove("value").ok_or("Missing reservation value")?)?;
        verify_reservation(&row, &expected)?;
        if row["value"]["state"] != "pending" {
            return Err("Expired job reservation already recorded".into());
        }
        let previous = revision(&row)?;
        row["value"]["state"] = json!("recorded");
        row["updatedAt"] = json!(now);
        row["revision"] = json!(previous + 1);
        let receipt = processing_receipt(asset, &row, 0, &now)?;
        let recorded = Put::builder()
            .table_name(&self.table)
            .set_item(Some(processing_record_item("hostRecords", &row)?))
            .condition_expression("#revision = :prior")
            .expression_attribute_names("#revision", "revision")
            .expression_attribute_values(":prior", AttributeValue::N(previous.to_string()))
            .build()?;
        let settled = Put::builder()
            .table_name(&self.table)
            .set_item(Some(processing_record_item("hostRecords", &receipt)?))
            .condition_expression("attribute_not_exists(pk)")
            .build()?;
        let fence = Update::builder()
            .table_name(&self.table)
            .key(
                "pk",
                AttributeValue::S("__ubeeq_repository_snapshot#hostRecords".into()),
            )
            .key("sk", AttributeValue::S("fence".into()))
            .update_expression("SET #version = :next")
            .expression_attribute_names("#version", "version")
            .expression_attribute_values(":next", AttributeValue::S(Uuid::new_v4().to_string()))
            .build()?;
        actions.extend([
            TransactWriteItem::builder().put(recorded).build(),
            TransactWriteItem::builder().put(settled).build(),
            TransactWriteItem::builder().update(fence).build(),
        ]);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reservations_bind_the_exact_job_and_source_independent_of_map_order() {
        let asset = json!({"id":"a","instanceId":"fixture","homeCellId":"a","creatorId":"owner","objectVersion":"v1"});
        let expected = reservation(&asset, &json!({"id":"job"}), "now").unwrap();
        let mut row = expected.clone();
        row.sort_all_objects();
        verify_reservation(&row, &expected).unwrap();
        for path in [
            "/id",
            "/instanceId",
            "/homeCellId",
            "/scopeId",
            "/key",
            "/value/assetId",
            "/value/objectVersion",
            "/value/jobId",
            "/value/input/creatorId",
            "/value/input/processingCreditsDelta",
        ] {
            let mut changed = row.clone();
            *changed.pointer_mut(path).unwrap() = json!("foreign");
            assert!(verify_reservation(&changed, &expected).is_err(), "{path}");
        }
    }
}
