//! Encrypted DynamoDB Commerce transactions for one deployment.
#[cfg(feature = "management")]
pub mod merchant;
#[cfg(feature = "management")]
pub mod observations;
#[cfg(feature = "management")]
mod offer;
#[cfg(feature = "management")]
pub mod orders;
#[cfg(feature = "management")]
pub mod setup;
mod state;
mod storage;
use aws_sdk_dynamodb::{
    Client,
    types::{AttributeValue as A, ConditionCheck, Put, TransactWriteItem},
};
use ring::digest;
use serde_json::{Value, json};
pub use state::Records;
use std::collections::HashMap;
use storage::Lease;
pub use storage::{StorageGuard, StorageLocks, StorageRepository};
use ubeeq_commerce::{
    Error, Result,
    member::{Repository, session},
};
use uuid::Uuid;
type Item = HashMap<String, A>;

#[cfg(feature = "management")]
fn validate_worker(worker: &str) -> Result<()> {
    if worker.trim().is_empty() || worker.len() > 256 || worker.chars().any(char::is_control) {
        return Err(Error::InvalidRecord);
    }
    Ok(())
}
const PART: usize = 180000;
fn checksum(s: &str) -> String {
    digest::digest(&digest::SHA256, s.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn text<'a>(item: &'a Item, k: &str) -> Result<&'a str> {
    item.get(k)
        .and_then(|x| x.as_s().ok())
        .map(String::as_str)
        .ok_or(Error::Storage)
}
fn number(item: &Item, k: &str) -> Result<u64> {
    item.get(k)
        .and_then(|x| x.as_n().ok()?.parse().ok())
        .ok_or(Error::Storage)
}
fn prefix_revision(s: &str) -> Option<u64> {
    let mut it = s.strip_prefix("DATA#")?.split('#');
    let rev = it.next()?;
    if rev.len() != 16
        || !rev.bytes().all(|b| b.is_ascii_digit())
        || Uuid::try_parse(it.next()?).is_err()
    {
        return None;
    }
    rev.parse().ok()
}
struct Head {
    revision: u64,
    prefix: String,
    parts: u64,
    checksum: String,
}
pub struct Store {
    client: Client,
    table: String,
    deployment: String,
    pk: String,
    sk: String,
    cipher: state::Cipher,
}
impl Store {
    pub fn new(
        client: Client,
        table: &str,
        deployment: &str,
        key: &str,
        partition: &str,
        sort: &str,
    ) -> Result<Self> {
        if table.is_empty()
            || deployment.is_empty()
            || partition == sort
            || [partition, sort].iter().any(|k| {
                matches!(
                    *k,
                    "" | "revision" | "parts" | "prefix" | "checksum" | "part" | "value"
                )
            })
        {
            return Err(Error::Storage);
        }
        Ok(Self {
            client,
            table: table.into(),
            deployment: deployment.into(),
            pk: partition.into(),
            sk: sort.into(),
            cipher: state::Cipher::new(key)?,
        })
    }
    fn key(&self, sk: &str) -> Item {
        HashMap::from([
            (
                self.pk.clone(),
                A::S(format!("COMMERCE#{}", self.deployment)),
            ),
            (self.sk.clone(), A::S(sk.into())),
        ])
    }
    async fn head(&self) -> Result<Option<Head>> {
        let reply = self
            .client
            .get_item()
            .table_name(&self.table)
            .set_key(Some(self.key("HEAD")))
            .consistent_read(true)
            .send()
            .await
            .map_err(|_| Error::Storage)?;
        let Some(item) = reply.item else {
            return Ok(None);
        };
        let revision = number(&item, "revision")?;
        let prefix = text(&item, "prefix")?;
        let parts = number(&item, "parts")?;
        if !(1..=9007199254740991).contains(&revision)
            || parts == 0
            || prefix_revision(prefix) != Some(revision)
            || !prefix.ends_with('#')
            || prefix.matches('#').count() != 3
        {
            return Err(Error::Storage);
        }
        Ok(Some(Head {
            revision,
            prefix: prefix.into(),
            parts,
            checksum: text(&item, "checksum")?.into(),
        }))
    }
    async fn rows(&self, prefix: &str) -> Result<Vec<Item>> {
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = self
                .client
                .query()
                .table_name(&self.table)
                .consistent_read(true)
                .key_condition_expression("#p=:p AND begins_with(#s,:s)")
                .expression_attribute_names("#p", &self.pk)
                .expression_attribute_names("#s", &self.sk)
                .expression_attribute_values(":p", A::S(format!("COMMERCE#{}", self.deployment)))
                .expression_attribute_values(":s", A::S(prefix.into()))
                .set_exclusive_start_key(cursor.clone())
                .send()
                .await
                .map_err(|_| Error::Storage)?;
            out.extend(page.items.unwrap_or_default());
            let Some(next) = page.last_evaluated_key.filter(|v| !v.is_empty()) else {
                break;
            };
            let next_key = text(&next, &self.sk)?;
            if text(&next, &self.pk)? != format!("COMMERCE#{}", self.deployment)
                || !text(&next, &self.sk)?.starts_with(prefix)
                || cursor
                    .as_ref()
                    .map(|old| text(old, &self.sk))
                    .transpose()?
                    .is_some_and(|s| s >= next_key)
            {
                return Err(Error::Storage);
            }
            cursor = Some(next);
        }
        Ok(out)
    }
    async fn load(&self) -> Result<(Option<Head>, Value)> {
        for _ in 0..4 {
            let Some(head) = self.head().await? else {
                return Ok((
                    None,
                    json!({"records":{},"uniques":{},"connections":{},"audits":[]}),
                ));
            };
            let rows = self.rows(&head.prefix).await?;
            let mut encoded = String::new();
            let mut valid = rows.len() as u64 == head.parts;
            for (i, row) in rows.iter().enumerate() {
                valid &= number(row, "part")? == i as u64
                    && text(row, &self.sk)? == format!("{}{i:08}", head.prefix);
                encoded.push_str(text(row, "value")?);
            }
            if valid && checksum(&encoded) == head.checksum {
                return Ok((Some(head), self.cipher.open(&encoded)?));
            }
            if self
                .head()
                .await?
                .is_none_or(|h| h.revision <= head.revision)
            {
                return Err(Error::Storage);
            }
        }
        Err(Error::StaleRevision)
    }
    async fn collect(&self, revision: u64, prefix: &str) -> Result<()> {
        for row in self.rows("DATA#").await? {
            let sk = text(&row, &self.sk)?;
            if !sk.starts_with(prefix) && prefix_revision(sk).is_some_and(|n| n <= revision) {
                self.client
                    .delete_item()
                    .table_name(&self.table)
                    .set_key(Some(self.key(sk)))
                    .send()
                    .await
                    .map_err(|_| Error::Storage)?;
            }
        }
        Ok(())
    }
    async fn publish(
        &self,
        old: u64,
        state: &Value,
        lease: Option<&Lease>,
        checks: Vec<ConditionCheck>,
    ) -> Result<()> {
        if old >= 9007199254740991 {
            return Err(Error::Storage);
        }
        let rev = old + 1;
        let id = Uuid::new_v4();
        let prefix = format!("DATA#{rev:016}#{id}#");
        let value = self.cipher.seal(state)?;
        let parts = value.len().div_ceil(PART);
        for (i, part) in value.as_bytes().chunks(PART).enumerate() {
            let mut row = self.key(&format!("{prefix}{i:08}"));
            row.insert("part".into(), A::N(i.to_string()));
            row.insert(
                "value".into(),
                A::S(
                    std::str::from_utf8(part)
                        .map_err(|_| Error::Storage)?
                        .into(),
                ),
            );
            self.client
                .put_item()
                .table_name(&self.table)
                .set_item(Some(row))
                .condition_expression("attribute_not_exists(#s)")
                .expression_attribute_names("#s", &self.sk)
                .send()
                .await
                .map_err(|_| Error::Storage)?;
        }
        let mut row = self.key("HEAD");
        row.extend([
            ("revision".into(), A::N(rev.to_string())),
            ("prefix".into(), A::S(prefix.clone())),
            ("checksum".into(), A::S(checksum(&value))),
            ("parts".into(), A::N(parts.to_string())),
        ]);
        let put = Put::builder()
            .table_name(&self.table)
            .set_item(Some(row))
            .expression_attribute_names("#r", "revision");
        let put = if old == 0 {
            put.condition_expression("attribute_not_exists(#r)")
        } else {
            put.condition_expression("#r=:r")
                .expression_attribute_values(":r", A::N(old.to_string()))
        };
        let op = TransactWriteItem::builder()
            .put(put.build().map_err(|_| Error::Storage)?)
            .build();
        // Preserve staged data on ambiguous outcomes. The next successful
        // publisher can safely collect unreachable generations.
        let mut write = self
            .client
            .transact_write_items()
            .client_request_token(id.to_string())
            .transact_items(op);
        if let Some(lease) = lease {
            write = write.transact_items(lease.condition(self)?);
        }
        for check in checks {
            write =
                write.transact_items(TransactWriteItem::builder().condition_check(check).build());
        }
        if let Err(err) = write.send().await {
            use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
            if let Some(TransactWriteItemsError::TransactionCanceledException(e)) =
                err.as_service_error()
                && e.cancellation_reasons()
                    .iter()
                    .any(|r| r.code() == Some("ConditionalCheckFailed"))
            {
                return Err(Error::StaleRevision);
            }
            return Err(Error::Storage);
        }
        let _ = self.collect(rev, &prefix).await;
        Ok(())
    }
    /// Never replay an arbitrary callback. StaleRevision requires fresh reads.
    pub async fn transaction<T>(
        &self,
        operation: impl FnOnce(&Records<'_>) -> Result<T>,
    ) -> Result<T> {
        self.transaction_with_lease(operation, None).await
    }
    async fn transaction_with_lease<T>(
        &self,
        operation: impl FnOnce(&Records<'_>) -> Result<T>,
        lease: Option<&Lease>,
    ) -> Result<T> {
        self.transaction_with_checks(operation, lease, vec![]).await
    }
    /// Fence a changed publication with trusted same-table authorization
    /// snapshots. A read-only callback does not evaluate write conditions.
    pub async fn guarded_transaction<T>(
        &self,
        checks: Vec<ConditionCheck>,
        operation: impl FnOnce(&Records<'_>) -> Result<T>,
    ) -> Result<T> {
        if checks.is_empty()
            || checks.len() > 99
            || checks.iter().any(|c| c.table_name() != self.table)
        {
            return Err(Error::ForeignScope);
        }
        self.transaction_with_checks(operation, None, checks).await
    }
    async fn transaction_with_checks<T>(
        &self,
        operation: impl FnOnce(&Records<'_>) -> Result<T>,
        lease: Option<&Lease>,
        checks: Vec<ConditionCheck>,
    ) -> Result<T> {
        if let Some(lease) = lease {
            lease.live()?;
        }
        let (head, state) = self.load().await?;
        let revision = head.map_or(0, |head| head.revision);
        let tx = Records {
            deployment: &self.deployment,
            state: state.clone().into(),
        };
        let result = operation(&tx)?;
        let changed = tx.state.into_inner();
        if changed != state {
            self.publish(revision, &changed, lease, checks).await?;
        } else if let Some(lease) = lease {
            lease.verify(self).await?;
        }
        Ok(result)
    }
    pub async fn revoke_session(&self, credential: &str) -> Result<()> {
        for _ in 0..8 {
            match self.transaction(|tx| session::revoke(tx, credential)).await {
                Err(Error::StaleRevision) => continue,
                result => return result,
            }
        }
        Err(Error::StaleRevision)
    }
    /// Use from a blocking worker outside an async runtime poll.
    pub fn repository(&self, runtime: tokio::runtime::Handle) -> Blocking<'_> {
        Blocking {
            store: self,
            runtime,
        }
    }
}
pub struct Blocking<'a> {
    store: &'a Store,
    runtime: tokio::runtime::Handle,
}
impl Repository for Blocking<'_> {
    type Tx<'a> = Records<'a>;
    fn transaction<T>(&mut self, operation: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        self.runtime.block_on(self.store.transaction(operation))
    }
}

#[cfg(test)]
mod password_tests;

#[cfg(feature = "cognito")]
pub mod cognito;

#[cfg(feature = "management")]
mod access;
#[cfg(feature = "management")]
pub use access::CollectionPreparation;
