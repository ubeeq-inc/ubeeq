//! Durable, actor-scoped Creator registration.
//!
//! The host authenticates the caller and supplies the home, validated profile
//! and trusted creation logic. This layer owns the original request identity,
//! replay rules and the two runtime host records. No remote side effects are
//! permitted during preparation or while a transaction is open.

mod records;
pub mod retained;

use serde_json::Value;
use uuid::Uuid;

/// Supplied by the authenticated host, never deserialized from an HTTP body.
/// The optional fingerprint binds additional normalized profile fields.
pub struct Intent<'a> {
    pub instance_id: &'a str,
    pub cell_id: &'a str,
    pub region: &'a str,
    pub actor_id: &'a str,
    pub handle: &'a str,
    pub display_name: &'a str,
    pub idempotency_key: Option<&'a str>,
    pub request_fingerprint: Option<&'a str>,
}

/// The ID cannot be selected by the creator factory or request body.
pub struct Admission<'a> {
    pub intent: Intent<'a>,
    creator: String,
    receipt: Option<(String, String)>,
}

impl Admission<'_> {
    pub fn creator_id(&self) -> &str {
        &self.creator
    }

    pub fn receipt_id(&self) -> Option<&str> {
        self.receipt.as_ref().map(|(_, id)| id.as_str())
    }
}

/// A trusted new Creator record, without storage-generated fields, plus any
/// evidence the host must check inside the accepting transaction.
pub struct Prepared<T> {
    pub record: Value,
    pub evidence: T,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    InvalidKey,
    InvalidFingerprint,
    InvalidCreation,
    Occupied,
    Reconcile,
    Conflict,
    Host(E),
}

impl<E> Error<E> {
    /// The original HTTP contract. The host must map its own failures without
    /// leaking provider errors or implying that an uncertain write failed.
    pub fn contract(&self) -> Option<(u16, &'static str, &'static str)> {
        Some(match self {
            Self::InvalidKey => (
                400,
                "invalid_creator_intent",
                "Creator request identity is invalid.",
            ),
            Self::InvalidFingerprint => (
                400,
                "invalid_creator_intent",
                "Creator request fingerprint is invalid.",
            ),
            Self::InvalidCreation => (
                503,
                "creator_creation_invalid",
                "Creator storage did not accept the requested identity.",
            ),
            Self::Occupied => (
                409,
                "creator_intake_requires_reconciliation",
                "This Creator already exists without the matching intake receipt.",
            ),
            Self::Reconcile => (
                409,
                "creator_intake_requires_reconciliation",
                "The saved Creator request requires reconciliation.",
            ),
            Self::Conflict => (
                409,
                "creator_intent_conflict",
                "This Creator request identity already belongs to different profile details.",
            ),
            Self::Host(_) => return None,
        })
    }
}

/// Preparation is read-only. The host must check current authority for every
/// transaction, including recovery. An unavailable durable store must fail.
#[allow(async_fn_in_trait)]
pub trait Host {
    type Error;
    type Evidence;
    type Tx<'a>: Transaction<Error = Self::Error, Evidence = Self::Evidence>
    where
        Self: 'a;

    async fn begin(&self, admission: &Admission<'_>) -> Result<Self::Tx<'_>, Self::Error>;
    async fn prepare(
        &self,
        admission: &Admission<'_>,
    ) -> Result<Prepared<Self::Evidence>, Self::Error>;
}

/// A validated identity handed to the trusted adapter in the accepting
/// transaction, only after confirming that no existing Creator occupies it.
/// A stored Creator or a replayed receipt cannot construct this value.
pub struct NewCreator<'a>(&'a Value);

impl NewCreator<'_> {
    pub fn record(&self) -> &Value {
        self.0
    }
}

/// All reads and conditional inserts belong to one consistent generation.
/// Reads must see staged writes. Dropping without finish must discard all
/// staged changes. A successful finish verifies the read set and commits
/// everything, including any host lifecycle records, in one atomic write.
#[allow(async_fn_in_trait)]
pub trait Transaction: Sized {
    type Error;
    type Evidence;
    async fn creator(&mut self, id: &str) -> Result<Option<Value>, Self::Error>;
    async fn host_record(&mut self, id: &str) -> Result<Option<Value>, Self::Error>;
    /// Enforce the current actor, inventory, policy and any other preconditions
    /// from preparation. Stage the exact new Creator and host lifecycle.
    async fn insert_creator(
        &mut self,
        creator: NewCreator<'_>,
        evidence: Self::Evidence,
    ) -> Result<Value, Self::Error>;
    /// Insert only if absent. The storage adapter supplies timestamps and revision.
    async fn insert_host_record(&mut self, record: Value) -> Result<(), Self::Error>;
    async fn finish(self) -> Result<(), Self::Error>;
}

async fn recover<T: Transaction>(
    tx: &mut T,
    a: &Admission<'_>,
) -> Result<Option<Value>, Error<T::Error>> {
    let Some(id) = a.receipt_id() else {
        return Ok(None);
    };
    let Some(receipt) = tx.host_record(id).await.map_err(Error::Host)? else {
        return Ok(None);
    };
    a.check_receipt(&receipt)?;
    let current = tx
        .creator(a.creator_id())
        .await
        .map_err(Error::Host)?
        .ok_or(Error::Reconcile)?;
    if !a.owns(&current) {
        return Err(Error::Reconcile);
    }
    Ok(Some(current))
}

async fn lookup<H: Host>(host: &H, a: &Admission<'_>) -> Result<Option<Value>, Error<H::Error>> {
    let mut tx = host.begin(a).await.map_err(Error::Host)?;
    let current = recover(&mut tx, a).await?;
    tx.finish().await.map_err(Error::Host)?;
    Ok(current)
}

// A successful call alone does not prove the adapter staged the intended
// receipt or directory in this transaction. Ignore storage-generated metadata.
async fn stage<T: Transaction>(tx: &mut T, record: Value) -> Result<(), Error<T::Error>> {
    let id = record["id"].as_str().ok_or(Error::InvalidCreation)?;
    tx.insert_host_record(record.clone())
        .await
        .map_err(Error::Host)?;
    let saved = tx
        .host_record(id)
        .await
        .map_err(Error::Host)?
        .ok_or(Error::InvalidCreation)?;
    if !records::preserved(&record, &saved) {
        return Err(Error::InvalidCreation);
    }
    Ok(())
}

async fn accept<H: Host>(host: &H, a: &Admission<'_>) -> Result<Value, Error<H::Error>> {
    let prepared = host.prepare(a).await.map_err(Error::Host)?;
    let mut tx = host.begin(a).await.map_err(Error::Host)?;
    if let Some(current) = recover(&mut tx, a).await? {
        tx.finish().await.map_err(Error::Host)?;
        return Ok(current);
    }
    a.check_request(&prepared.record)?;
    if tx
        .creator(a.creator_id())
        .await
        .map_err(Error::Host)?
        .is_some()
    {
        return Err(Error::Occupied);
    }
    let created = tx
        .insert_creator(NewCreator(&prepared.record), prepared.evidence)
        .await
        .map_err(Error::Host)?;
    let saved = tx
        .creator(a.creator_id())
        .await
        .map_err(Error::Host)?
        .ok_or(Error::InvalidCreation)?;
    if saved != created || saved["revision"] != 1 || !records::preserved(&prepared.record, &saved) {
        return Err(Error::InvalidCreation);
    }
    stage(&mut tx, a.directory(&saved)).await?;
    if let Some(receipt) = a.request_record(&saved) {
        stage(&mut tx, receipt).await?;
    }
    tx.finish().await.map_err(Error::Host)?;
    Ok(saved)
}

/// Recover a keyed request before expensive preparation and again inside the
/// accepting transaction. On an error, perform only a read-back. No failure
/// path repeats a write or restores old values over a subsequently edited row.
/// The host must recheck access before presenting the result or activating it.
pub async fn create<H: Host>(host: &H, intent: Intent<'_>) -> Result<Value, Error<H::Error>> {
    let admission = Admission::new(intent)?;
    if admission.receipt_id().is_none() {
        return accept(host, &admission).await;
    }
    if let Some(current) = lookup(host, &admission).await? {
        return Ok(current);
    }
    match accept(host, &admission).await {
        Ok(created) => Ok(created),
        Err(error) => lookup(host, &admission).await?.ok_or(error),
    }
}

impl<'a> Admission<'a> {
    fn new<E>(intent: Intent<'a>) -> Result<Self, Error<E>> {
        if intent.request_fingerprint.is_some_and(|h| {
            h.len() != 64
                || !h
                    .bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        }) {
            return Err(Error::InvalidFingerprint);
        }
        let (creator, receipt) = if let Some(key) = intent.idempotency_key {
            if !(1..=128).contains(&key.len())
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(Error::InvalidKey);
            }
            let digest = records::digest(&[intent.instance_id, intent.actor_id, key]);
            (
                format!("creator-{digest}"),
                Some((digest.clone(), format!("creator-intake-{digest}"))),
            )
        } else {
            (Uuid::new_v4().to_string(), None)
        };
        if [
            intent.instance_id,
            intent.cell_id,
            intent.region,
            intent.actor_id,
            intent.handle,
            intent.display_name,
        ]
        .iter()
        .any(|field| field.is_empty())
        {
            return Err(Error::InvalidCreation);
        }
        Ok(Self {
            intent,
            creator,
            receipt,
        })
    }
}
