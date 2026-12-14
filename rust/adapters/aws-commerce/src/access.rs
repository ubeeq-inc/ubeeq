//! Managed collection access. The adapter owns the lock and the repository
//! together so that an unrelated lock cannot authorize publication.
use super::{StorageGuard, StorageLocks, Store};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::runtime::Handle;
use ubeeq_commerce::{Result, member::Repository, refresh};

/// Trusted policy and object preparation for the supplied offer's deployment,
/// owner and environment. Check the current source revision before returning
/// prepared contents. Return None when the offer needs no dynamic preparation.
pub trait CollectionPreparation {
    fn assert_eligible(&mut self, current: &Value) -> Result<()>;
    fn prepare(&mut self, current: &Value) -> Result<Option<Value>>;
}

struct Source<'a, P> {
    locks: StorageLocks<'a>,
    preparation: &'a mut P,
}

impl<P: CollectionPreparation> refresh::CollectionSource for Source<'_, P> {
    type Guard = StorageGuard;
    fn lock(&mut self, scope: &Value) -> Result<StorageGuard> {
        self.locks.acquire(scope)
    }
    fn assert_eligible(&mut self, current: &Value) -> Result<()> {
        self.preparation.assert_eligible(current)
    }
    fn prepare(&mut self, current: &Value) -> Result<Option<Value>> {
        self.preparation.prepare(current)
    }
}

impl Store {
    /// Call on a blocking worker with a freshly resolved Commerce subject.
    /// Each refresh uses its own renewable storage lease. Failed refreshes
    /// retain prior contents and require durable diagnostics before access.
    /// Gift claims and the access response share the final transaction.
    pub fn access_with_refresh(
        &self,
        runtime: Handle,
        subject: &str,
        clock: impl Fn() -> OffsetDateTime,
        preparation: &mut impl CollectionPreparation,
    ) -> Result<Value> {
        let (mut repo, locks) = self.storage_repository(runtime);
        let offers = repo.transaction(|tx| refresh::candidates(tx, subject, clock()))?;
        refresh::run(
            &mut repo,
            offers,
            &mut Source { locks, preparation },
            &clock,
        )?;
        repo.transaction(|tx| ubeeq_commerce::my_access(tx, subject, clock()))
    }
}
