//! Completion of an already issued private original upload. Command
//! authority is separate from physical custody and from download access.
use super::admission::{
    self, Actor, Change, Command, Current, Decision, Failure, Outcome, State, denied, refused,
};
use super::*;
use std::time::{Duration, Instant};

/// The host reads these records together and includes all of their revisions
/// in the guard. A missing intent or required audit can never prove readiness.
pub struct Evidence<G> {
    pub current: Current<G>,
    pub intent: Value,
    pub audit: Option<Value>,
}

pub enum Attempt {
    /// Physical custody is durable. The journal records whether the source
    /// contents have also been accepted.
    Recorded,
    /// This particular preparation lost its writer. Never restart the
    /// decoder, provider submission or settlement in this command.
    Retired,
}

#[allow(async_fn_in_trait)]
pub trait Host: admission::Host {
    /// Complete only the one immutable provider upload in this session.
    /// This is invoked at most once, after a negative recovery read.
    async fn finish_provider(&self, session: &Session<'_>) -> Result<Value>;
    /// Register the positive receipt before attempting logical acceptance.
    /// Return Retired when a prepared output capability has been retired.
    /// Never turn a missing repository acknowledgement into a new attempt.
    async fn record(&self, session: &Session<'_>, receipt: &Value) -> Result<Attempt> {
        self.complete(session, receipt).await?;
        Ok(Attempt::Recorded)
    }
    /// Return current policy conditions, including the current reservation
    /// when require_reservation is true. Bind them to the original key.
    async fn policy(
        &self,
        session: &Session<'_>,
        require_reservation: bool,
    ) -> Result<Decision<Self::Policy>>;
    /// The guard must cover current actor, source, journal, usage intent
    /// and any completion audit. Confirm it atomically with policy.
    async fn evidence(
        &self,
        actor: Actor<'_>,
        intent_id: &str,
        audit_id: &str,
    ) -> Result<Evidence<Self::Guard>>;
    /// Verify the actual immutable version at the provider after another
    /// writer has accepted a source. No writes or preparation are allowed.
    async fn read_version(&self, session: &Session<'_>) -> Result<Option<Value>>;
    /// Wait asynchronously between observation reads. No transaction or
    /// storage lease may be held across this wait.
    async fn wait(&self, duration: Duration);
}

fn authorized<'a, G>(actor: &'a Actor<'_>, current: &'a Current<G>) -> Command<Session<'a>> {
    actor.check(current)?;
    let session = actor.session(current)?;
    if session.value()["actorId"] != actor.actor_id {
        return Err(Failure::Refused {
            status: 403,
            code: "upload_identity_conflict".into(),
        });
    }
    if !matches!(
        current.file["uploadState"].as_str(),
        Some("pending" | "ready")
    ) || !current.file["cancellation"].is_null()
        || matches!(session.phase(), Phase::Closing | Phase::Sealed)
        || session.value().get("removal").is_some()
    {
        return Err(refused("upload_not_pending"));
    }
    if session.value().get("provider").is_none() {
        return Err(refused("upload_not_issued"));
    }
    Ok(session)
}

fn unchanged(initial: &Session<'_>, latest: &Session<'_>, object: &Value) -> Result<()> {
    // Preserve every immutable field, including provider identity, admission
    // window, region and routing revision. Only custody can advance here.
    let identity = |s: &Session<'_>| {
        let mut value = s.record().clone();
        let row = value.as_object_mut().expect("validated session");
        row.remove("updatedAt");
        row.remove("revision");
        let payload = row
            .get_mut("value")
            .and_then(Value::as_object_mut)
            .expect("validated journal");
        for k in ["phase", "usageIntentId", "completedObject"] {
            payload.remove(k);
        }
        value
    };
    if identity(initial) != identity(latest)
        || natural(&latest.record()["revision"])? < natural(&initial.record()["revision"])?
        || (latest.record()["revision"] == initial.record()["revision"]
            && latest.record() != initial.record())
        || (initial.phase() == Phase::Completed && latest.phase() != Phase::Completed)
        || latest
            .value()
            .get("completedObject")
            .is_some_and(|v| v != object)
        || initial
            .value()
            .get("usageIntentId")
            .is_some_and(|i| latest.value().get("usageIntentId") != Some(i))
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

async fn current_policy<H: Host>(
    host: &H,
    session: &Session<'_>,
    reserved: bool,
) -> Command<H::Policy> {
    match host.policy(session, reserved).await? {
        Decision::Allow(guard) => Ok(guard),
        Decision::Deny(reason) => Err(denied(reason, "upload_admission_denied")),
    }
}

fn check_audit(
    s: &Session<'_>,
    file: &Value,
    object: &Value,
    audit: &Value,
    id: &str,
) -> Result<()> {
    let detail = &audit["detail"];
    let revision = natural(&detail["revision"])?;
    if file["uploadState"] != "ready"
        || file["checksumSha256"] != object["checksum"]
        || audit["auditId"] != id
        || audit["action"] != "source_file.upload.completed"
        || audit["actorUserId"] != s.value()["actorId"]
        || detail["fileId"] != s.file_id()
        || detail["creatorId"] != s.scope().creator
        || detail["objectVersion"] != object["versionId"]
        || detail["uploadState"] != "ready"
        || revision == 0
        || revision > natural(&file["revision"])?
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// A read conflict only re-enters the evidence read. Never reissue a
/// completion, re-run preparation or deliver usage in this loop.
async fn response(
    host: &impl Host,
    actor: Actor<'_>,
    initial: &Session<'_>,
    object: &Value,
    mode: ReadMode,
) -> Command<Outcome> {
    let audit_id = format!(
        "source-completed-{}",
        evidence(&json!([initial.record()["id"], object["versionId"]]))
    );
    let expected = initial.retain(object)?;
    let intent = expected.intent();
    let retired = matches!(mode, ReadMode::Retired);
    let winner = !matches!(mode, ReadMode::Direct { .. });
    let attempts = if retired { 201 } else { 5 };
    let deadline = Instant::now() + Duration::from_secs(5);
    for n in 0..attempts {
        if retired && n > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            host.wait(remaining.min(Duration::from_millis(25))).await;
            if Instant::now() >= deadline {
                break;
            }
        }
        let proof = host.evidence(actor, intent.id(), &audit_id).await?;
        let session = authorized(&actor, &proof.current)?;
        unchanged(initial, &session, object)?;
        let ready = session.phase() == Phase::Completed;
        if winner && !ready {
            if retired {
                current_policy(host, &session, false).await?;
                continue;
            }
            return Err(mode.failure().into());
        }
        let file = &proof.current.file;
        match session.phase() {
            Phase::Completed => check_audit(
                &session,
                file,
                object,
                proof.audit.as_ref().ok_or(Error::Conflict)?,
                &audit_id,
            )?,
            Phase::Retained if file["uploadState"] == "pending" && proof.audit.is_none() => (),
            _ => return Err(Error::Conflict.into()),
        }
        let settled = intent.acknowledged(&proof.intent)?;
        if matches!(mode, ReadMode::Direct { pending: false, .. }) && !settled {
            return Err(Error::Conflict.into());
        }
        if winner && host.read_version(&session).await?.as_ref() != Some(object) {
            return Err(mode.failure().into());
        }
        // A first receipt may represent retained bytes when metadata
        // admission is denied. It cannot authorize a download or publish.
        let policy = if winner || n > 0 || matches!(mode, ReadMode::Direct { retry: true, .. }) {
            Some(current_policy(host, &session, winner && !settled).await?)
        } else {
            None
        };
        if host
            .commit(proof.current.guard, policy, Change::Confirm)
            .await?
        {
            return Ok(Outcome {
                file: proof.current.file,
                state: if ready {
                    State::Completed
                } else {
                    State::Retained
                },
                object: Some(object.clone()),
                usage_pending: !settled,
            });
        }
    }
    Err(mode.failure().into())
}

#[derive(Clone, Copy)]
enum ReadMode {
    Direct { pending: bool, retry: bool },
    Reconcile(Error),
    Retired,
}

impl ReadMode {
    fn failure(self) -> Error {
        if let Self::Reconcile(error) = self {
            error
        } else {
            Error::Conflict
        }
    }
}

async fn physical(host: &impl Host, s: &Session<'_>) -> Result<Value> {
    if let Some(known) = s.value().get("completedObject") {
        return Ok(known.clone());
    }
    if let Some(known) = host.recover_completion(s).await? {
        return Ok(known);
    }
    match host.finish_provider(s).await {
        Ok(object) => Ok(object),
        Err(error) => host.recover_completion(s).await?.ok_or(error),
    }
}

/// Complete the upload for its initiating actor. Callers may require
/// stricter policy on recovery. This flag must come from the host.
/// Transient read races are bounded. A command never has a second
/// physical submission, even after an ambiguous provider acknowledgement.
pub async fn complete(
    host: &impl Host,
    actor: Actor<'_>,
    require_current_policy: bool,
) -> Command<Outcome> {
    actor.validate()?;
    for n in 0..5 {
        let current = host.observe(actor).await?;
        authorized(&actor, &current)?;
        let row = current.journal.ok_or(Error::Conflict)?;
        let session = Session::read(actor.scope, &row)?;
        let retry = require_current_policy || n > 0;
        let policy = if retry {
            Some(current_policy(host, &session, false).await?)
        } else {
            None
        };
        if !host.commit(current.guard, policy, Change::Confirm).await? {
            continue;
        }
        let object = physical(host, &session).await?;
        session.verify_receipt(&object)?;
        let mode = match host.record(&session, &object).await {
            Ok(Attempt::Recorded) => {
                let actual = lifecycle::reload(host, &session).await?;
                let saved = Session::read(actor.scope, &actual)?;
                unchanged(&session, &saved, &object)?;
                if saved.value()["completedObject"] != object {
                    return Err(Error::Conflict.into());
                }
                saved.durable_intent()?;
                let pending = admission::settle(host, &saved).await?;
                return response(
                    host,
                    actor,
                    &saved,
                    &object,
                    ReadMode::Direct { pending, retry },
                )
                .await;
            }
            Ok(Attempt::Retired) => ReadMode::Retired,
            Err(error @ (Error::Uncertain | Error::Conflict)) => ReadMode::Reconcile(error),
            Err(error) => return Err(error.into()),
        };
        return response(host, actor, &session, &object, mode).await;
    }
    Err(Error::Conflict.into())
}
