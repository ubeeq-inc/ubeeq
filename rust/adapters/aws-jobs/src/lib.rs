//! Fixed-table SDK persistence for the original JSON durable job records.
//! Queue state is not account, actor, source or configured-host authority.
mod document;
pub mod notifications;
use aws_sdk_dynamodb::{
    Client,
    error::{ProvideErrorMetadata, SdkError},
    types::{ConditionCheck, TransactWriteItem},
};
use serde_json::{Value, json};
use ubeeq_durable_jobs::{Condition, Error, ObservedLease, Page, Result, Store};
pub struct DynamoJobs {
    client: Client,
    table: String,
}
fn sdk_error<E: ProvideErrorMetadata>(error: SdkError<E>) -> Error {
    match error.as_service_error() {
        Some(e) => Error {
            name: e.code().unwrap_or("Error").into(),
            message: e
                .message()
                .unwrap_or("Durable queue persistence requires reconciliation.")
                .into(),
            code: None,
        },
        None => Error::external("Durable queue persistence requires reconciliation."),
    }
}
impl DynamoJobs {
    pub fn new(client: Client, table: String) -> Result<Self> {
        if table.is_empty() {
            return Err(Error::external("A fixed durable queue table is required."));
        }
        Ok(Self { client, table })
    }
    pub fn client(&self) -> &Client {
        &self.client
    }
    pub fn table(&self) -> &str {
        &self.table
    }
    fn frame(value: &Value) -> Result<Value> {
        Ok(
            json!({"pk":format!("durableJobs#{}",text(value,"id")?),"sk":"record","repository":"durableJobs","id":value["id"],"revision":value["revision"],"value":value}),
        )
    }
    fn extract(frame: Value) -> Result<Value> {
        let value = frame["value"].clone();
        let id = text(&value, "id")?;
        if frame["pk"] != format!("durableJobs#{id}")
            || frame["sk"] != "record"
            || frame["repository"] != "durableJobs"
            || frame["id"] != id
            || frame["revision"] != value["revision"]
            || !value["revision"]
                .as_u64()
                .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        {
            return Err(Error::external(
                "The original durable job record requires reconciliation.",
            ));
        }
        Ok(value)
    }
    /// This observed lease comes from THIS actual SDK store. The resulting
    /// condition must join the same transaction as all host effects; a prior
    /// point read or same-address foreign store is not an accepting capability.
    pub fn lease_guard(&self, lease: &ObservedLease<'_, Self>) -> Result<TransactWriteItem> {
        let job = lease
            .record_for(self)
            .ok_or_else(|| Error::external("The actual same-store queue lease is required."))?;
        let guard = ConditionCheck::builder()
            .table_name(&self.table)
            .set_key(Some(document::item(
                &json!({"pk":format!("durableJobs#{}",text(job,"id")?),"sk":"record"}),
            )?))
            .condition_expression("#revision = :revision AND #value = :prior")
            .expression_attribute_names("#revision", "revision")
            .expression_attribute_names("#value", "value")
            .set_expression_attribute_values(Some(document::item(
                &json!({":revision":job["revision"],":prior":job}),
            )?))
            .build()
            .map_err(|_| Error::external("Invalid native lease condition."))?;
        Ok(TransactWriteItem::builder().condition_check(guard).build())
    }
}
impl Store for DynamoJobs {
    async fn read(&self, id: &str) -> Result<Option<Value>> {
        let result = self
            .client
            .get_item()
            .table_name(&self.table)
            .set_key(Some(document::item(
                &json!({"pk":format!("durableJobs#{id}"),"sk":"record"}),
            )?))
            .consistent_read(true)
            .send()
            .await
            .map_err(sdk_error)?;
        result
            .item
            .map(document::document)
            .transpose()?
            .map(Self::extract)
            .transpose()
    }
    async fn page(&self, cursor: Option<Value>) -> Result<Page> {
        let result = self
            .client
            .query()
            .table_name(&self.table)
            .index_name("repository-id-index")
            .key_condition_expression("#repository = :repository")
            .expression_attribute_names("#repository", "repository")
            .set_expression_attribute_values(Some(document::item(
                &json!({":repository":"durableJobs"}),
            )?))
            .set_exclusive_start_key(cursor.as_ref().map(document::item).transpose()?)
            .limit(100)
            .send()
            .await
            .map_err(sdk_error)?;
        Ok(Page {
            items: result
                .items
                .unwrap_or_default()
                .into_iter()
                .map(|v| Self::extract(document::document(v)?))
                .collect::<Result<_>>()?,
            cursor: result
                .last_evaluated_key
                .map(document::document)
                .transpose()?,
        })
    }
    async fn create(&self, value: Value) -> Result<()> {
        let frame = Self::frame(&value)?;
        document::check_budget(&frame)?;
        self.client
            .put_item()
            .table_name(&self.table)
            .set_item(Some(document::item(&frame)?))
            .condition_expression("attribute_not_exists(pk)")
            .send()
            .await
            .map_err(sdk_error)?;
        Ok(())
    }
    async fn replace(&self, prior: &Value, value: Value, condition: Condition) -> Result<()> {
        let frame = Self::frame(&value)?;
        if matches!(condition, Condition::Revision) {
            document::check_budget(&frame)?;
        }
        let mut request = self
            .client
            .put_item()
            .table_name(&self.table)
            .set_item(Some(document::item(&frame)?))
            .expression_attribute_names("#revision", "revision")
            .expression_attribute_values(":revision", document::attribute(&prior["revision"])?);
        request=match condition {
            Condition::Revision=>request.condition_expression("attribute_exists(pk) AND #revision = :revision"),
            Condition::Claim {expired,now}=>request.condition_expression("attribute_exists(pk) AND #revision = :revision AND #value.#cell = :cell AND #value.#state = :state AND #value.#due <= :now")
                .expression_attribute_names("#value","value").expression_attribute_names("#cell","cellId").expression_attribute_names("#state","state").expression_attribute_names("#due",if expired {"leaseExpiresAt"}else{"availableAt"})
                .expression_attribute_values(":cell",document::attribute(&prior["cellId"])?).expression_attribute_values(":state",document::attribute(&prior["state"])?).expression_attribute_values(":now",document::attribute(&json!(now))?),
            Condition::Leased {now}=>request.condition_expression("attribute_exists(pk) AND #revision = :revision AND #value.#state = :leased AND #value.#owner = :owner AND #value.#expiry > :now")
                .expression_attribute_names("#value","value").expression_attribute_names("#state","state").expression_attribute_names("#owner","correlationId").expression_attribute_names("#expiry","leaseExpiresAt")
                .expression_attribute_values(":leased",document::attribute(&json!("leased"))?).expression_attribute_values(":owner",document::attribute(&prior["correlationId"])?).expression_attribute_values(":now",document::attribute(&json!(now))?),
        };
        request.send().await.map_err(|e| {
            let e = sdk_error(e);
            if e.name == "ConditionalCheckFailedException" {
                Error::conflict(
                    prior["id"].as_str().unwrap_or(""),
                    prior["revision"].as_u64().unwrap_or(0),
                )
            } else {
                e
            }
        })?;
        Ok(())
    }
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .ok_or_else(|| Error::external("The original durable job record requires reconciliation."))
}
