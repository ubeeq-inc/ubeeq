//! Lease and reconcile verified Commerce inputs using trusted read-only transports.
//! The host binds a store to one deployment, owns the clock and signer, and must
//! not publish, charge or mutate provider state in either observation callback.
use super::{Error, Result, Store, Value};
use std::time::Duration;
use time::OffsetDateTime;
use ubeeq_commerce::{
    reconciliation::{self, Check},
    webhook,
};

/// A queue-wide maintenance pass may have scheduled work already. An independent
/// poller can instead admit a bounded batch in the same transaction as its claim.
#[derive(Clone, Copy, Debug)]
pub enum Checks {
    AlreadyScheduled,
    Schedule { limit: usize, recent_days: u32 },
}

/// One deployment's observer. Leases and outcomes are authoritative in the store.
/// The proof signer is the same one used for member recovery in this deployment.
pub struct ObservationWorker<'a, Clock, Sign> {
    store: &'a Store,
    worker: &'a str,
    timeout: Duration,
    now: Clock,
    sign: Sign,
}

impl Store {
    /// The timeout applies to a single independent provider read. Leave room in
    /// the five-minute job lease for connection lookup and the final transaction.
    pub fn observations<'a, Clock, Sign>(
        &'a self,
        worker: &'a str,
        timeout: Duration,
        now: Clock,
        sign: Sign,
    ) -> Result<ObservationWorker<'a, Clock, Sign>>
    where
        Clock: Fn() -> OffsetDateTime,
        Sign: Fn(&[u8]) -> String,
    {
        if worker.trim().is_empty()
            || worker.len() > 256
            || worker.chars().any(char::is_control)
            || timeout.is_zero()
            || timeout >= Duration::from_secs(300)
        {
            return Err(Error::InvalidRecord);
        }
        Ok(ObservationWorker {
            store: self,
            worker,
            timeout,
            now,
            sign,
        })
    }
}

impl<Clock, Sign> ObservationWorker<'_, Clock, Sign>
where
    Clock: Fn() -> OffsetDateTime,
    Sign: Fn(&[u8]) -> String,
{
    async fn connection(&self, id: &str, eligible: impl FnOnce(&Value) -> bool) -> Result<Value> {
        if id.trim().is_empty() {
            return Err(Error::InvalidRecord);
        }
        let record = self
            .store
            .transaction(|tx| tx.webhook_connection(id))
            .await?
            .ok_or(Error::ForeignScope)?;
        if !eligible(&record) {
            return Err(Error::ForeignScope);
        }
        Ok(record)
    }

    /// Process at most one previously verified inbox entry. Unknown notification
    /// kinds that require no remote data never enter the provider callback.
    pub async fn event(
        &self,
        read: impl AsyncFnOnce(&Value, &str, &Value) -> Result<Vec<Value>>,
    ) -> Result<Option<String>> {
        let Some(work) = self
            .store
            .transaction(|tx| webhook::claim(tx, self.worker, (self.now)()))
            .await?
        else {
            return Ok(None);
        };
        let attempt = async {
            let app = self
                .connection(work.connection_id(), |v| work.matches_connection(v))
                .await?;
            let evidence = match work.request((self.now)())? {
                Some((kind, resource)) => {
                    tokio::time::timeout(self.timeout, read(&app, kind, &resource))
                        .await
                        .map_err(|_| Error::WorkUnavailable)??
                }
                None => Vec::new(),
            };
            self.store
                .transaction(|tx| {
                    tx.check_webhook_connection(&app)?;
                    work.complete_with_claims(tx, &evidence, (self.now)(), &self.sign)
                })
                .await
        }
        .await;
        if let Err(error) = attempt {
            // Retry itself checks the original lease. A lost acknowledgement
            // or a later claim must never turn completed work into a retry.
            self.store
                .transaction(|tx| work.retry(tx, (self.now)()))
                .await?;
            return Err(error);
        }
        Ok(Some(work.id().to_owned()))
    }

    /// Recheck a pending checkout or recent payment against its stored connection.
    /// No externally supplied resource ID can choose the account or source row.
    pub async fn reconcile(
        &self,
        checks: Checks,
        read: impl AsyncFnOnce(&Value, &Check) -> Result<(Vec<Value>, Option<String>)>,
    ) -> Result<Option<String>> {
        let Some(work) = self
            .store
            .transaction(|tx| {
                let now = (self.now)();
                if let Checks::Schedule { limit, recent_days } = checks {
                    reconciliation::schedule(tx, now, limit, recent_days)?;
                }
                reconciliation::claim(tx, self.worker, now)
            })
            .await?
        else {
            return Ok(None);
        };
        let attempt = async {
            let id = work.source()["connectionId"]
                .as_str()
                .ok_or(Error::InvalidRecord)?;
            let app = self.connection(id, |v| work.matches(v)).await?;
            let (rows, status) = tokio::time::timeout(self.timeout, read(&app, &work))
                .await
                .map_err(|_| Error::WorkUnavailable)??;
            self.store
                .transaction(|tx| {
                    tx.check_webhook_connection(&app)?;
                    work.complete(tx, &rows, status.as_deref(), (self.now)(), &self.sign)
                })
                .await
        }
        .await;
        if let Err(error) = attempt {
            self.store
                .transaction(|tx| work.retry(tx, (self.now)()))
                .await?;
            return Err(error);
        }
        Ok(Some(work.id().to_owned()))
    }
}
