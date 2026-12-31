//! Maintain one due merchant connection for a trusted deployment. External
//! effects run under the owner and environment lease, outside transactions.
//! Observed object identities survive across independent scheduled turns.
use super::{Error, Records, Result, StorageGuard, StorageRepository, Store, digest, json};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::Arc;
use time::OffsetDateTime;
use tokio::runtime::Handle;
use ubeeq_commerce::{
    Transaction,
    management::{
        Manager,
        connections::{Command, Completion, Decision, Receipt},
    },
    mapping::Actor,
    member::Repository,
};

const LIMIT: usize = 20;

/// Stable identity of one encrypted object. Use a write-once key for every
/// credential. The storage generation check is separate and mandatory.
pub struct Binding {
    id: String,
    fingerprint: String,
}
impl Binding {
    /// Use the canonical physical key, bucket and exact encrypted body.
    /// Never supply plaintext tokens or credentials to this method.
    pub fn from_ciphertext(bucket: &str, key: &str, body: &[u8]) -> Result<Self> {
        if bucket.is_empty() || bucket.contains('\0') || key.is_empty() || body.is_empty() {
            return Err(Error::InvalidRecord);
        }
        let mut hash = digest::Context::new(&digest::SHA256);
        hash.update(bucket.as_bytes());
        hash.update(&[0]);
        hash.update(body);
        Ok(Self {
            id: URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, key.as_bytes()).as_ref()),
            fingerprint: URL_SAFE_NO_PAD.encode(hash.finish().as_ref()),
        })
    }

    /// Bind during connection creation, before uploading, or on the first
    /// authenticated observation of a legacy object. Never rebind a key.
    pub fn verify(&self, tx: &impl Transaction, prior: &Receipt) -> Result<()> {
        const KIND: &str = "paymentCredentialObject";
        let status = prior.public_status()?;
        if status["deploymentId"] != tx.deployment()
            || !matches!(status["environment"].as_str(), Some("sandbox" | "live"))
            || ["ownerId", "id"]
                .iter()
                .any(|key| status[*key].as_str().is_none_or(str::is_empty))
        {
            return Err(Error::ForeignScope);
        }
        let record = json!({
            "schemaVersion":1, "id":self.id, "deploymentId":status["deploymentId"],
            "ownerId":status["ownerId"], "environment":status["environment"],
            "connectionId":status["id"], "objectFingerprint":self.fingerprint
        });
        match tx.get(KIND, &self.id)? {
            None => tx.insert(KIND, &record, None),
            Some(found) if found == record => Ok(()),
            Some(_) => Err(Error::StaleRevision),
        }
    }
}

/// A host-private capability to revoke only the object just inspected.
pub struct Observed<T> {
    reference: String,
    binding: Binding,
    ticket: T,
}
impl<T> Observed<T> {
    pub fn new(reference: &str, binding: Binding, ticket: T) -> Self {
        Self {
            reference: reference.to_owned(),
            binding,
            ticket,
        }
    }
}

/// Use only this registration's environment and configured provider endpoint.
/// The callback is an identity for matching registered hooks, never a target.
pub struct Registration<'a> {
    pub environment: &'a str,
    pub client_id: &'a str,
    pub callback: &'a str,
}

/// Implementations bind a single deployment and validate every reference
/// before reading. Never expose tickets, credentials or raw provider errors.
/// All callbacks run outside the repository transaction. A missing object
/// must be distinguished from an unavailable or ambiguous read.
#[allow(async_fn_in_trait)]
pub trait Vault: Send + 'static {
    type Ticket;
    fn deployment(&self) -> &str;
    /// Return None only for confirmed absence at a valid immutable key.
    async fn observe(&self, reference: &str) -> Result<Option<Observed<Self::Ticket>>>;
    /// List the app's registered hooks on each attempt and remove only exact
    /// matches. Verify the lease before each effect. Reconcile an unknown
    /// result before issuing another mutation. Return a safe provider code.
    async fn disconnect(
        &self,
        guard: &StorageGuard,
        registration: Registration<'_>,
        ticket: &Self::Ticket,
    ) -> Decision<()>;
    /// Revoke the exact observed version conditionally. A lost reply is an error.
    async fn revoke(&self, ticket: Self::Ticket) -> Result<()>;
}

/// Aggregate results. Conflicting or uncertain records stay discoverable.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Report {
    pub selected: bool,
    pub disconnected: bool,
    pub retired: usize,
    pub conflicts: usize,
    pub retryable: usize,
    pub deferred: usize,
}
impl Report {
    fn failure(&mut self, error: Error) {
        match error {
            Error::StaleRevision
            | Error::IdentityConflict
            | Error::ForeignScope
            | Error::InvalidCredentials
            | Error::InvalidRecord => self.conflicts += 1,
            _ => self.retryable += 1,
        }
    }
}

struct Turn<'a, V> {
    repo: StorageRepository<'a>,
    guard: StorageGuard,
    manager: Manager<'a>,
    env: &'a str,
    vault: &'a V,
    clock: fn() -> OffsetDateTime,
    runtime: Handle,
}

#[derive(Clone, Copy)]
enum Purpose {
    Disconnect,
    Retire,
}

fn provider_error(code: &'static str) -> &'static str {
    match code {
        "invalid_credentials"
        | "invalid_callback_base"
        | "invalid_provider_id"
        | "connection_busy"
        | "provider_invalid_response"
        | "provider_rejected"
        | "merchant_action_required"
        | "rate_limited"
        | "missing_permissions" => code,
        _ => "provider_outcome_unknown",
    }
}

impl<V: Vault> Turn<'_, V> {
    fn apply(&mut self, command: Command<'_>) -> Result<Receipt> {
        self.repo.transaction(|tx| {
            tx.change_paypal(&self.manager, self.env, command, (self.clock)())?
                .map_err(|_| Error::StaleRevision)
        })
    }
    fn authorize(
        &mut self,
        purpose: Purpose,
        prior: &Receipt,
        reference: &str,
        observed: Option<&Observed<V::Ticket>>,
    ) -> Result<()> {
        if observed.is_some_and(|v| v.reference != reference) {
            return Err(Error::ForeignScope);
        }
        self.repo.transaction(|tx: &Records<'_>| {
            let allowed = match purpose {
                Purpose::Disconnect => {
                    prior.credential() == Some(reference)
                        && tx.can_disconnect_paypal_credential(&self.manager, self.env, prior)?
                }
                Purpose::Retire => {
                    tx.can_retire_paypal_credential(&self.manager, self.env, prior, reference)?
                }
            };
            if !allowed {
                return Err(Error::IdentityConflict);
            }
            if let Some(object) = observed {
                object.binding.verify(tx, prior)?;
            }
            Ok(())
        })
    }
    fn disconnect(
        &mut self,
        prior: &Receipt,
        observed: &mut Option<Observed<V::Ticket>>,
    ) -> Result<Decision<()>> {
        let Some(reference) = prior.credential() else {
            // Without a credential, a recorded webhook cannot be reconciled.
            if prior
                .public_status()?
                .get("webhookId")
                .is_some_and(|id| !id.is_null())
            {
                return Err(Error::InvalidCredentials);
            }
            return Ok(Ok(()));
        };
        let registration = Registration {
            environment: self.env,
            client_id: prior.client()?,
            callback: prior.callback()?,
        };
        self.authorize(Purpose::Disconnect, prior, reference, None)?;
        let object = self
            .runtime
            .block_on(self.vault.observe(reference))?
            .ok_or(Error::InvalidCredentials)?;
        self.authorize(Purpose::Disconnect, prior, reference, Some(&object))?;
        self.guard.verify_current()?;
        let result = self.runtime.block_on(self.vault.disconnect(
            &self.guard,
            registration,
            &object.ticket,
        ));
        *observed = Some(object);
        Ok(result)
    }
    fn revoke(
        &mut self,
        prior: &Receipt,
        reference: &str,
        observed: &mut Option<Observed<V::Ticket>>,
    ) -> Result<()> {
        self.authorize(Purpose::Retire, prior, reference, None)?;
        let object = if observed.as_ref().is_some_and(|o| o.reference == reference) {
            observed.take()
        } else {
            self.runtime.block_on(self.vault.observe(reference))?
        };
        self.authorize(Purpose::Retire, prior, reference, object.as_ref())?;
        if let Some(object) = object {
            self.guard.verify_current()?;
            self.runtime.block_on(self.vault.revoke(object.ticket))?;
        }
        Ok(())
    }
    fn run(mut self, id: &str, pass: i64, report: &mut Report) -> Result<()> {
        let mut prior = self.apply(Command::Maintain { id })?;
        let mut observed = None;
        if prior.disconnect_pending() {
            let outcome = match self.disconnect(&prior, &mut observed) {
                Ok(Ok(())) => Completion::Disconnected,
                Ok(Err(code)) => {
                    report.retryable += 1;
                    Completion::Failed(provider_error(code))
                }
                Err(error) => {
                    report.failure(error);
                    Completion::Failed("credentials_unavailable")
                }
            };
            prior = self.apply(Command::Complete {
                prior: &prior,
                outcome,
            })?;
            report.disconnected = prior.public_status()?["state"] == "disconnected";
        }
        let mut pending = prior.retired()?;
        report.deferred = pending.len().saturating_sub(LIMIT);
        if report.deferred > 0 {
            rotate(&mut pending, pass);
        }
        for reference in pending.iter().take(LIMIT) {
            match self.revoke(&prior, reference, &mut observed) {
                Ok(()) => {
                    prior = self.apply(Command::Complete {
                        prior: &prior,
                        outcome: Completion::Retired(reference),
                    })?;
                    report.retired += 1;
                }
                Err(error) => report.failure(error),
            }
        }
        self.guard.verify_current()
    }
}

fn rotate<T>(items: &mut [T], pass: i64) {
    let slot = pass.rem_euclid(items.len() as i64);
    items.rotate_left(slot as usize);
}

impl Store {
    /// Select at most one stored owner and environment per turn. Recheck
    /// eligibility under the same lock as the interactive connection path.
    /// No caller-supplied owner, provider URL or credential is accepted.
    pub async fn maintain_paypal(
        self: &Arc<Self>,
        vault: impl Vault,
        clock: fn() -> OffsetDateTime,
    ) -> Result<Report> {
        if vault.deployment() != self.deployment {
            return Err(Error::ForeignScope);
        }
        let now = clock();
        let mut candidates = self.transaction(|tx| tx.paypal_maintenance(now)).await?;
        if candidates.is_empty() {
            return Ok(Report::default());
        }
        // Use a separate round counter for the inner page. Advancing both
        // by the same minute can repeatedly select the same blocked subset.
        let minute = now.unix_timestamp().div_euclid(60);
        let pass = minute.div_euclid(candidates.len() as i64);
        rotate(&mut candidates, minute);
        let (owner, env, id) = candidates.swap_remove(0);
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut report = Report {
                selected: true,
                ..Default::default()
            };
            let manager = Manager::authorize(
                Actor {
                    deployment: &store.deployment,
                    owner: &owner,
                    subject: "paypal-maintenance",
                },
                |a| a.deployment == vault.deployment(),
            )?;
            let runtime = Handle::current();
            let (repo, locks) = store.storage_repository(runtime.clone());
            let guard = match locks.acquire_connection(&owner, &env) {
                Ok(guard) => guard,
                Err(Error::StaleRevision) => {
                    report.retryable += 1;
                    return Ok(report);
                }
                Err(error) => return Err(error),
            };
            Turn {
                repo,
                guard,
                manager,
                env: &env,
                vault: &vault,
                clock,
                runtime,
            }
            .run(&id, pass, &mut report)?;
            Ok(report)
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}
