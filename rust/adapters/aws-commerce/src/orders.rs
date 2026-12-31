//! Creation and capture on the deployment's encrypted checkout repository.
//! The host supplies current catalogue eligibility and the provider transport.
//! Only independently observed payments can grant access.
use super::{Error, Result, Store, Value};
use std::time::Duration;
use time::OffsetDateTime;
use ubeeq_commerce::{Transaction, creation};

mod capture;
pub use capture::CaptureProvider;

// Bound each provider call within the five-minute delivery lease.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(75);

fn active_customer(tx: &impl Transaction, order: &Value) -> Result<()> {
    let customer = order["customerId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or(Error::InvalidRecord)?;
    let row = tx.get("customer", customer)?.ok_or(Error::InvalidRecord)?;
    if order["deploymentId"] != tx.deployment()
        || row["deploymentId"] != order["deploymentId"]
        || row["id"] != customer
        || row["ownerId"] != customer
        || row["environment"] != "live"
        || !row["erasedAt"].is_null()
    {
        return Err(Error::ForeignScope);
    }
    Ok(())
}

impl Store {
    /// Process one queued order creation. The eligibility port checks current
    /// host policy. The transport must use the original stored reference for
    /// provider idempotency and never collect payment during creation.
    pub async fn create_checkout_order(
        &self,
        worker: &str,
        clock: impl Fn() -> OffsetDateTime,
        eligible: impl AsyncFnOnce(&Value, &Value) -> Result<()>,
        create: impl AsyncFnOnce(&Value, &Value, &Value) -> Result<Value>,
    ) -> Result<Option<String>> {
        super::validate_worker(worker)?;
        let Some(work) = self
            .transaction(|tx| creation::claim(tx, worker, clock()))
            .await?
        else {
            return Ok(None);
        };
        let attempt = async {
            let order = work.order();
            let offer = work.offer();
            eligible(order, offer).await?;
            let connection = self
                .transaction(|tx| {
                    work.current(tx, clock())?;
                    active_customer(tx, order)?;
                    tx.payment_connection(order)
                })
                .await?;
            let receipt = tokio::time::timeout(PROVIDER_TIMEOUT, create(order, offer, &connection))
                .await
                .map_err(|_| Error::WorkUnavailable)??;
            self.transaction(|tx| {
                active_customer(tx, order)?;
                tx.complete_creation(&work, &connection, &receipt, clock())
            })
            .await
        }
        .await;
        if let Err(error) = attempt {
            self.transaction(|tx| work.retry(tx, clock())).await?;
            return Err(error);
        }
        Ok(Some(work.id().to_owned()))
    }
}
