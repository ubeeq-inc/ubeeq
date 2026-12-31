use super::{Error, PROVIDER_TIMEOUT, Result, Store, Value, active_customer};
use time::OffsetDateTime;
use tokio::runtime::Handle;
use ubeeq_commerce::{
    Transaction,
    capture::{self, Host, Observation},
    settlement,
};

/// Policy and provider ports for one deployment. Observation is read-only.
/// Approval must be for this exact order. A capture uses the stored request
/// ID and returns evidence read back from the provider, never the POST alone.
#[allow(async_fn_in_trait)]
pub trait CaptureProvider {
    type Approval<'a>;

    fn eligible(&mut self, order: &Value, offer: &Value) -> Result<()>;
    async fn observe<'a>(
        &mut self,
        order: &'a Value,
        connection: &Value,
    ) -> Result<Observation<Self::Approval<'a>>>;
    async fn capture(&mut self, approval: Self::Approval<'_>, order: &Value) -> Result<Vec<Value>>;
}

struct Guarded<'a, P> {
    store: &'a Store,
    runtime: Handle,
    provider: &'a mut P,
    connection: Option<Value>,
}

impl<P: CaptureProvider> Guarded<'_, P> {
    fn current(&self, order: &Value) -> Result<Value> {
        self.runtime.block_on(self.store.transaction(|tx| {
            active_customer(tx, order)?;
            let app = tx.payment_connection(order)?;
            if self
                .connection
                .as_ref()
                .is_some_and(|original| *original != app)
            {
                return Err(Error::StaleRevision);
            }
            Ok(app)
        }))
    }
}

impl<P: CaptureProvider> Host for Guarded<'_, P> {
    type Approval<'a> = P::Approval<'a>;
    fn eligible(&mut self, order: &Value, offer: &Value) -> Result<()> {
        self.provider.eligible(order, offer)?;
        self.connection = Some(self.current(order)?);
        Ok(())
    }
    fn observe<'a>(&mut self, order: &'a Value) -> Observation<Self::Approval<'a>> {
        let Some(app) = &self.connection else {
            return Observation::Unknown;
        };
        self.runtime
            .block_on(async {
                tokio::time::timeout(PROVIDER_TIMEOUT, self.provider.observe(order, app)).await
            })
            .ok()
            .and_then(Result::ok)
            .unwrap_or(Observation::Unknown)
    }
    fn capture(&mut self, approval: Self::Approval<'_>, order: &Value) -> Result<Vec<Value>> {
        // The shared queue has already reserved the only send. Any conflict,
        // including an account change here, requires observation on retry.
        self.current(order)?;
        self.runtime
            .block_on(async {
                tokio::time::timeout(PROVIDER_TIMEOUT, self.provider.capture(approval, order)).await
            })
            .map_err(|_| Error::WorkUnavailable)?
    }
    fn settle(
        &mut self,
        tx: &impl Transaction,
        order: &Value,
        rows: &[Value],
        now: OffsetDateTime,
    ) -> Result<()> {
        let id = order["connectionId"].as_str().ok_or(Error::InvalidRecord)?;
        let connection = self.connection.as_ref().ok_or(Error::InvalidRecord)?;
        if tx.checkout_connection(id)?.as_ref() != Some(connection) {
            return Err(Error::StaleRevision);
        }
        settlement::settle_capture(tx, order, rows, now)
    }
}

impl Store {
    /// Run inside a blocking worker using the supplied Tokio runtime. The
    /// caller must bind the store and provider to the same tenant and cell.
    /// Later attempts reconcile a reserved capture and cannot send it twice.
    pub fn capture_checkout(
        &self,
        runtime: Handle,
        worker: &str,
        clock: impl Fn() -> OffsetDateTime,
        provider: &mut impl CaptureProvider,
    ) -> Result<Option<String>> {
        super::super::validate_worker(worker)?;
        let mut repo = self.repository(runtime.clone());
        capture::run_next(
            &mut repo,
            worker,
            clock,
            &mut Guarded {
                store: self,
                runtime,
                provider,
                connection: None,
            },
        )
    }
}
