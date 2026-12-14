//! Creator storage serialization shared by both Commerce environments.
use super::*;
use aws_sdk_dynamodb::types::ConditionCheck;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::runtime::Handle;

fn millis() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Storage)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Storage)
}

#[derive(Clone)]
pub(super) struct Lease {
    key: Item,
    token: String,
    valid: Arc<AtomicBool>,
}
impl Lease {
    pub(super) fn live(&self) -> Result<()> {
        if self.valid.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(Error::StaleRevision)
        }
    }
    pub(super) async fn verify(&self, store: &Store) -> Result<()> {
        self.verify_table(&store.client, &store.table).await
    }
    async fn verify_table(&self, client: &Client, table: &str) -> Result<()> {
        let reply = client
            .get_item()
            .table_name(table)
            .set_key(Some(self.key.clone()))
            .consistent_read(true)
            .send()
            .await
            .map_err(|_| Error::Storage)?;
        let row = reply.item().ok_or(Error::StaleRevision)?;
        if text(row, "token")? != self.token || number(row, "expires")? < millis()? {
            return Err(Error::StaleRevision);
        }
        self.live()
    }
    pub(super) fn condition(&self, store: &Store) -> Result<TransactWriteItem> {
        self.live()?;
        let check = ConditionCheck::builder()
            .table_name(&store.table)
            .set_key(Some(self.key.clone()))
            .condition_expression("#t=:t AND #e>=:now")
            .expression_attribute_names("#t", "token")
            .expression_attribute_names("#e", "expires")
            .expression_attribute_values(":t", A::S(self.token.clone()))
            .expression_attribute_values(":now", A::N(millis()?.to_string()))
            .build()
            .map_err(|_| Error::Storage)?;
        Ok(TransactWriteItem::builder().condition_check(check).build())
    }
    async fn heartbeat(&self, client: Client, table: String) -> Result<()> {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let now = millis()?;
            client
                .update_item()
                .table_name(&table)
                .set_key(Some(self.key.clone()))
                .update_expression("SET #e=:next")
                .condition_expression("#t=:t AND #e>=:now")
                .expression_attribute_names("#t", "token")
                .expression_attribute_names("#e", "expires")
                .expression_attribute_values(":t", A::S(self.token.clone()))
                .expression_attribute_values(":now", A::N(now.to_string()))
                .expression_attribute_values(":next", A::N((now + 60_000).to_string()))
                .send()
                .await
                .map_err(|_| Error::Storage)?;
        }
    }
}
type Slot = Rc<RefCell<Option<Lease>>>;

/// Use this pair only inside a blocking worker. Pass the repository to the
/// member library and the lock handle to the trusted collection source.
pub struct StorageRepository<'a> {
    repo: Blocking<'a>,
    slot: Slot,
}
pub struct StorageLocks<'a> {
    store: &'a Store,
    runtime: Handle,
    slot: Slot,
}
pub struct StorageGuard {
    slot: Slot,
    runtime: Handle,
    client: Client,
    table: String,
    task: tokio::task::JoinHandle<()>,
}
impl Store {
    pub fn storage_repository(&self, runtime: Handle) -> (StorageRepository<'_>, StorageLocks<'_>) {
        let slot = Slot::default();
        (
            StorageRepository {
                repo: self.repository(runtime.clone()),
                slot: slot.clone(),
            },
            StorageLocks {
                store: self,
                runtime,
                slot,
            },
        )
    }
}
impl Repository for StorageRepository<'_> {
    type Tx<'a> = Records<'a>;
    fn transaction<T>(&mut self, operation: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        let lease = self.slot.borrow().clone();
        self.repo.runtime.block_on(
            self.repo
                .store
                .transaction_with_lease(operation, lease.as_ref()),
        )
    }
}
impl StorageLocks<'_> {
    /// Storage uses the live lock even for sandbox offers. Only trusted
    /// offer rows returned by the scoped repository should be passed here.
    pub fn acquire(&self, offer: &Value) -> Result<StorageGuard> {
        let store = self.store;
        if offer["deploymentId"] != store.deployment
            || !matches!(offer["environment"].as_str(), Some("live" | "sandbox"))
        {
            return Err(Error::ForeignScope);
        }
        let owner = offer["ownerId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(Error::ForeignScope)?;
        self.acquire_connection(owner, "live")
    }
    /// PayPal uses separate locks for live and sandbox, matching the Node store.
    pub fn acquire_connection(&self, owner: &str, environment: &str) -> Result<StorageGuard> {
        let store = self.store;
        if owner.is_empty() || !matches!(environment, "sandbox" | "live") {
            return Err(Error::ForeignScope);
        }
        if self.slot.borrow().is_some() {
            return Err(Error::StaleRevision);
        }
        if [&store.pk, &store.sk]
            .iter()
            .any(|k| matches!(k.as_str(), "token" | "expires"))
        {
            return Err(Error::Storage);
        }
        let id = checksum(&json!([store.deployment, owner, environment]).to_string());
        let lease = Lease {
            key: store.key(&format!("LOCK#{id}")),
            token: Uuid::new_v4().to_string(),
            valid: Arc::new(AtomicBool::new(true)),
        };
        let now = millis()?;
        self.runtime
            .block_on(
                store
                    .client
                    .put_item()
                    .table_name(&store.table)
                    .set_item(Some(lease.key.clone()))
                    .item("token", A::S(lease.token.clone()))
                    .item("expires", A::N((now + 60_000).to_string()))
                    .condition_expression("attribute_not_exists(#t) OR #e<:now")
                    .expression_attribute_names("#t", "token")
                    .expression_attribute_names("#e", "expires")
                    .expression_attribute_values(":now", A::N(now.to_string()))
                    .send(),
            )
            .map_err(|e| {
                if e.as_service_error()
                    .is_some_and(|s| s.is_conditional_check_failed_exception())
                {
                    Error::StaleRevision
                } else {
                    Error::Storage
                }
            })?;
        let renewal = lease.clone();
        let client = store.client.clone();
        let table = store.table.clone();
        let task = self.runtime.spawn(async move {
            let _ = renewal.heartbeat(client, table).await;
            renewal.valid.store(false, Ordering::Release);
        });
        self.slot.replace(Some(lease));
        Ok(StorageGuard {
            slot: self.slot.clone(),
            runtime: self.runtime.clone(),
            client: store.client.clone(),
            table: store.table.clone(),
            task,
        })
    }
}
impl Drop for StorageGuard {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(lease) = self.slot.take() {
            lease.valid.store(false, Ordering::Release);
            // An ambiguous release must never remove a successor's lease.
            let _ = self.runtime.block_on(
                self.client
                    .delete_item()
                    .table_name(&self.table)
                    .set_key(Some(lease.key))
                    .condition_expression("#t=:t")
                    .expression_attribute_names("#t", "token")
                    .expression_attribute_values(":t", A::S(lease.token))
                    .send(),
            );
        }
    }
}

impl StorageRepository<'_> {
    /// Fence both the creator storage lease and current management permissions.
    pub fn guarded_transaction<T>(
        &self,
        checks: Vec<ConditionCheck>,
        operation: impl FnOnce(&Records<'_>) -> Result<T>,
    ) -> Result<T> {
        let lease = self.slot.borrow().clone().ok_or(Error::StaleRevision)?;
        let store = self.repo.store;
        if checks.is_empty()
            || checks.len() > 98
            || checks.iter().any(|c| c.table_name() != store.table)
        {
            return Err(Error::ForeignScope);
        }
        self.repo
            .runtime
            .block_on(store.transaction_with_checks(operation, Some(&lease), checks))
    }
}

#[cfg(feature = "management")]
impl ubeeq_commerce::discord::Locks for StorageLocks<'_> {
    type Guard = StorageGuard;
    fn acquire_role(&self, owner: &str) -> Result<StorageGuard> {
        if !owner
            .strip_prefix("discord-role-")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(Error::ForeignScope);
        }
        self.acquire(
            &json!({"deploymentId":self.store.deployment,"ownerId":owner,"environment":"live"}),
        )
    }
}
#[cfg(feature = "management")]
impl ubeeq_commerce::discord::Lease for StorageGuard {
    fn verify(&self) -> Result<()> {
        self.verify_current()
    }
}
impl StorageGuard {
    pub fn verify_current(&self) -> Result<()> {
        self.runtime.block_on(self.verify_async())
    }
    pub async fn verify_async(&self) -> Result<()> {
        let lease = self.slot.borrow().clone().ok_or(Error::StaleRevision)?;
        lease.verify_table(&self.client, &self.table).await
    }
}
