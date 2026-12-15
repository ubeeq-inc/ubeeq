//! Durable original recovery. Only the host opens repository transactions,
//! authenticates the saved actor, owns the physical adapter and settles usage.
use super::*;

/// The owned journal is the source of truth. All reads include the complete
/// scope. Every write must condition on the supplied revision and body.
/// Reject absent authority or missing storage support with an error.
#[allow(async_fn_in_trait)]
pub trait UploadStore {
    async fn upload(&self, scope: Scope<'_>, id: &str) -> Result<Option<Value>>;
    async fn file(&self, scope: Scope<'_>, file: &str) -> Result<Option<Value>>;

    /// Persist a journal transition. When supplied, compare the exact Source
    /// record in the same transaction, including its cancellation marker.
    async fn replace(
        &self,
        expected: &Session<'_>,
        next: &Value,
        source: Option<&Value>,
    ) -> Result<()>;

    /// Atomically record the physical version and enqueue positive usage.
    /// Recheck the saved actor, current policy and source for logical completion.
    /// A denied or cancelled file still requires the retained physical record.
    async fn complete(&self, expected: &Session<'_>, object: &Value) -> Result<()>;

    /// Atomically record the permanent fence and enqueue closure settlement.
    /// A fence object remains in storage even after the original is gone.
    async fn closed(&self, expected: &Session<'_>, seal: &Value) -> Result<()>;

    /// Deliver or verify the exact persisted accounting intent. Only report
    /// success after matching the acknowledged creator, key, bytes and proof.
    /// Return AccountingPending only when the matching input is durable and
    /// retriable. Missing or inconsistent evidence is a hard failure.
    async fn settle(&self, expected: &Session<'_>, input: &Value) -> Result<()>;

    /// Idempotent by the immutable absence proof and original usage key.
    async fn settle_removal(&self, expected: &Session<'_>, input: &Value) -> Result<()>;
}

pub enum Seal {
    Sealed(Value),
    Completed(Value),
}

/// Storage calls run outside repository transactions. Never issue a second
/// upload. A lost response must be reconciled by the exact stored identity.
#[allow(async_fn_in_trait)]
pub trait Originals {
    async fn recover_completion(&self, session: &Session<'_>) -> Result<Option<Value>>;
    async fn seal(&self, session: &Session<'_>) -> Result<Seal>;
    /// Reconcile this version only. A missing current object is not a proof.
    /// The adapter must preserve the permanent upload fence across retries.
    async fn remove_owned(&self, target: &Removal) -> Result<Value>;
}

async fn current(host: &impl UploadStore, scope: Scope<'_>, file: &str) -> Result<Value> {
    let id = scope.journal_id(file)?;
    let row = host.upload(scope, &id).await?.ok_or(Error::Unavailable)?;
    if Session::read(scope, &row)?.file_id() != file {
        return Err(Error::Conflict);
    }
    Ok(row)
}

pub(super) async fn reload(host: &impl UploadStore, previous: &Session<'_>) -> Result<Value> {
    let next = current(host, previous.scope(), previous.file_id()).await?;
    let old = previous.record();
    if next["value"]["requestHash"] != old["value"]["requestHash"]
        || next["value"]["createdAt"] != old["value"]["createdAt"]
        || next["value"]["expiresAt"] != old["value"]["expiresAt"]
        || [
            "provider",
            "closingAt",
            "completedObject",
            "usageIntentId",
            "seal",
            "closureIntentId",
        ]
        .iter()
        .any(|&key| {
            old["value"]
                .get(key)
                .is_some_and(|v| next["value"].get(key) != Some(v))
        })
        || old["value"]
            .get("removal")
            .and_then(Value::as_object)
            .is_some_and(|prior| {
                prior
                    .iter()
                    .any(|(key, v)| next["value"]["removal"].get(key) != Some(v))
            })
        || (next["revision"] == old["revision"] && next != *old)
        || natural(&next["revision"])? < natural(&old["revision"])?
    {
        return Err(Error::Conflict);
    }
    Ok(next)
}

async fn finish(host: &impl UploadStore, session: &Session<'_>, object: &Value) -> Result<Value> {
    session.verify_receipt(object)?;
    if matches!(session.phase(), Phase::Sealed)
        || session
            .value()
            .get("completedObject")
            .is_some_and(|v| v != object)
    {
        return Err(Error::Conflict);
    }
    host.complete(session, object).await?;
    let next = reload(host, session).await?;
    if next["value"]["completedObject"] != *object
        || !matches!(
            Session::read(session.scope(), &next)?.phase(),
            Phase::Completed | Phase::Retained
        )
    {
        return Err(Error::Conflict);
    }
    Ok(next)
}

pub(super) async fn close<H: UploadStore + Originals>(
    host: &H,
    scope: Scope<'_>,
    mut row: Value,
    clock: &impl Fn() -> i64,
) -> Result<Value> {
    let session = Session::read(scope, &row)?;
    if matches!(session.phase(), Phase::Prepared | Phase::Issued) {
        let mut value = session.value().clone();
        value["phase"] = json!("closing");
        value["closingAt"] = json!(iso(clock())?);
        host.replace(&session, &value, None).await?;
        row = reload(host, &session).await?;
    }
    let closing = Session::read(scope, &row)?;
    match closing.phase() {
        Phase::Sealed | Phase::Retained | Phase::Completed => return Ok(row),
        Phase::Closing => {}
        _ => return Err(Error::Conflict),
    }
    let seal = if closing.value().get("provider").is_some() {
        match host.seal(&closing).await? {
            Seal::Completed(obj) => return finish(host, &closing, &obj).await,
            Seal::Sealed(seal) => seal,
        }
    } else {
        let at = &closing.value()["closingAt"];
        json!({"state":"sealed","proofId":evidence(&json!([row["id"],"never-issued",at])),"closedAt":at})
    };
    closing.verify_seal(&seal)?;
    host.closed(&closing, &seal).await?;
    let next = reload(host, &closing).await?;
    if next["value"]["seal"] != seal || next["value"]["phase"] != "sealed" {
        return Err(Error::Conflict);
    }
    Ok(next)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub phase: Phase,
    pub usage_pending: bool,
}

/// Recover an already issued original. No new capability is created. A failed
/// delivery stays in the durable outbox for the next repair turn.
pub async fn recover<H: UploadStore + Originals>(
    host: &H,
    scope: Scope<'_>,
    file: &str,
    clock: &impl Fn() -> i64,
) -> Result<Recovery> {
    let row = current(host, scope, file).await?;
    let session = Session::read(scope, &row)?;
    let next = match session.phase() {
        Phase::Closing => close(host, scope, row, clock).await?,
        Phase::Prepared | Phase::Issued
            if instant(text(&session.value()["expiresAt"])?)? <= clock() =>
        {
            close(host, scope, row, clock).await?
        }
        Phase::Prepared => return Err(Error::Unavailable),
        Phase::Issued => match host.recover_completion(&session).await? {
            Some(receipt) => finish(host, &session, &receipt).await?,
            None => row,
        },
        Phase::Retained | Phase::Completed => {
            finish(host, &session, &session.value()["completedObject"]).await?
        }
        Phase::Sealed => row,
    };
    let current = Session::read(scope, &next)?;
    let usage_pending = if let Some(input) = current.settlement()? {
        match host.settle(&current, &input).await {
            Ok(()) => false,
            Err(Error::AccountingPending) => true,
            Err(error) => return Err(error),
        }
    } else {
        false
    };
    Ok(Recovery {
        phase: current.phase(),
        usage_pending,
    })
}

/// Recheck cancellation and the positive settlement, retain an immutable
/// removal intent, checkpoint absence, then post the matching negative fact.
pub async fn purge_cancelled<H: UploadStore + Originals>(
    host: &H,
    scope: Scope<'_>,
    file: &str,
    clock: &impl Fn() -> i64,
) -> Result<u64> {
    let source = host.file(scope, file).await?.ok_or(Error::Conflict)?;
    purge_source(host, scope, file, &source, clock).await
}

pub(super) async fn purge_source<H: UploadStore + Originals>(
    host: &H,
    scope: Scope<'_>,
    file: &str,
    source: &Value,
    clock: &impl Fn() -> i64,
) -> Result<u64> {
    if source["uploadState"] != "cancelled" {
        return Err(Error::Conflict);
    }
    instant(text(&source["cancellation"]["requestedAt"])?)?;
    text(&source["cancellation"]["requestedByUserId"])?;
    let initial = current(host, scope, file).await?;
    Session::read(scope, &initial)?.verify_file(source)?;
    let mut row = close(host, scope, initial, clock).await?;
    let session = Session::read(scope, &row)?;
    session.verify_file(source)?;
    let input = session.settlement()?.ok_or(Error::AccountingPending)?;
    host.settle(&session, &input).await?;
    if session.phase() == Phase::Sealed {
        return Ok(0);
    }
    let intent = session.removal_intent(source, &iso(clock())?)?;
    if session.value().get("removal").is_none() {
        let mut value = session.value().clone();
        value["removal"] = intent.clone();
        host.replace(&session, &value, Some(source)).await?;
    }
    row = reload(host, &session).await?;
    let live = Session::read(scope, &row)?;
    let saved = &live.value()["removal"];
    if saved["request"] != intent["request"]
        || saved["cancellation"] != intent["cancellation"]
        || saved["targetFingerprint"] != intent["targetFingerprint"]
    {
        return Err(Error::Conflict);
    }
    if saved.get("proof").is_none() {
        let actual = host.file(scope, file).await?.ok_or(Error::Conflict)?;
        if actual != *source {
            return Err(Error::Conflict);
        }
        let target = live.committed_removal(&actual)?;
        let result = host.remove_owned(&target).await?;
        let proof = target.absence(&result)?;
        let mut value = live.value().clone();
        value["removal"]["proof"] = proof.proof().clone();
        host.replace(&live, &value, None).await?;
        row = reload(host, &live).await?;
        if row["value"]["removal"]["proof"] != result {
            return Err(Error::Conflict);
        }
    }
    let confirmed = Session::read(scope, &row)?;
    let removal = confirmed.removal_accounting()?;
    if confirmed.value()["removal"].get("accountedAt").is_none() {
        host.settle_removal(&confirmed, &removal).await?;
        let mut value = confirmed.value().clone();
        value["removal"]["accountedAt"] = json!(iso(clock())?);
        host.replace(&confirmed, &value, None).await?;
    }
    natural(&removal["storageBytesRemoved"])
}
