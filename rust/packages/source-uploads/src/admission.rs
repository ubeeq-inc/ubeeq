//! Client-side command handling for private original upload capabilities.
//!
//! Only the authenticated host supplies actor and scope. Every repository
//! step returns or consumes a guard over the same source, Creator, membership
//! and journal. Provider IO happens between transactions.
use super::finalization::source_role;
use super::*;

pub const MAX_LIFETIME_MS: i64 = 15 * 60 * 1000;

#[derive(Clone, Copy)]
pub struct Actor<'a> {
    pub scope: Scope<'a>,
    pub actor_id: &'a str,
    pub file_id: &'a str,
}

/// A coherent read under the actor's current (server resolved) authority.
/// The host checks account state, safety policy, cell routing and any holds
/// before returning this view, including on replay.
pub struct Current<G> {
    pub guard: G,
    pub creator: Value,
    pub access: Value,
    pub file: Value,
    pub journal: Option<Value>,
}

pub enum Decision<T> {
    Allow(T),
    Deny(Option<String>),
}

/// A definite command refusal, or a repository/provider failure. Never
/// convert an uncertain result into a successful admission.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Refused { status: u16, code: String },
    Store(Error),
}
impl From<Error> for Failure {
    fn from(value: Error) -> Self {
        Self::Store(value)
    }
}
pub(super) type Command<T> = std::result::Result<T, Failure>;
pub(super) fn refused(code: &str) -> Failure {
    Failure::Refused {
        status: 409,
        code: code.into(),
    }
}
pub(super) fn denied(reason: Option<String>, fallback: &str) -> Failure {
    Failure::Refused {
        status: 403,
        code: denial_code(reason, fallback),
    }
}
fn denial_code(reason: Option<String>, fallback: &str) -> String {
    reason
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
        .unwrap_or_else(|| fallback.into())
}

/// This response can contain signed capabilities. It is only for the
/// initiating actor, must be marked no-store and must never be logged.
pub struct Issued {
    pub file: Value,
    pub upload: Value,
    pub object: Option<Value>,
    pub completed: bool,
    pub usage_pending: bool,
}

impl Issued {
    /// Wire response for the authenticated actor only. Do not cache or log.
    pub fn into_value(self) -> Value {
        let mut reply = json!({"file":self.file,"state":if self.completed{"completed"}else{"issued"},
            "upload":self.upload,"completed":self.completed,"usagePending":self.usage_pending});
        if let Some(object) = self.object {
            reply["object"] = object;
        }
        reply
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Sealed,
    Retained,
    Completed,
}

/// The observed physical result after closure or finalization. A retained
/// object is a storage receipt and does not grant any access to the bytes.
pub struct Outcome {
    pub file: Value,
    pub state: State,
    pub object: Option<Value>,
    pub usage_pending: bool,
}
impl Outcome {
    pub fn into_value(self) -> Value {
        let state = match self.state {
            State::Sealed => "sealed",
            State::Retained => "retained",
            State::Completed => "completed",
        };
        let mut reply = json!({"file":self.file,"state":state,"usagePending":self.usage_pending});
        if let Some(object) = self.object {
            reply["object"] = object;
        }
        reply
    }
}

pub enum Change<'a> {
    /// Create the exact row under an absence condition.
    Create(&'a Value),
    /// Save a new journal value using the observed revision and prior value.
    Replace(&'a Value),
    /// Verify current access and journal once more before sending a response.
    Confirm,
    /// Update the previously observed source and append its audit atomically.
    Cancel { file: &'a Value, audit: &'a Value },
}

#[allow(async_fn_in_trait)]
pub trait Host: UploadStore + Originals {
    type Guard;
    type Policy;
    async fn observe(&self, actor: Actor<'_>) -> Result<Current<Self::Guard>>;
    /// Compare every fact in the guard and any supplied quota conditions
    /// atomically with the requested change. Return false only for a known
    /// lost conditional race. Report a missing acknowledgement as Uncertain.
    async fn commit(
        &self,
        guard: Self::Guard,
        policy: Option<Self::Policy>,
        change: Change<'_>,
    ) -> Result<bool>;
    /// Reserve exactly once using the supplied original storage identity.
    async fn reserve(&self, input: &Value) -> Result<Decision<()>>;
    /// Return current policy and reservation checks for the next transaction.
    async fn admission(&self, input: &Value) -> Result<Decision<Self::Policy>>;
    /// Generate a private, conditional write for this journal identity.
    /// Repeating the same request cannot create another physical upload.
    /// The capability stays internal until it is saved and rechecked.
    async fn issue(&self, input: &Value) -> Result<Value>;
}

impl Actor<'_> {
    pub(super) fn validate(&self) -> Result<()> {
        self.scope.object_key(self.file_id)?;
        if self.actor_id.trim().is_empty() {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub(super) fn check<G>(&self, current: &Current<G>) -> Result<&'static str> {
        let scope = self.scope;
        let creator = &current.creator;
        let file = &current.file;
        if file["fileId"] != self.file_id
            || file["creatorId"] != scope.creator
            || file.get("tenantId").is_some_and(|v| *v != scope.tenant)
            || creator["id"] != scope.creator
            || creator["instanceId"] != scope.instance
            || creator["homeCellId"] != scope.cell
            || creator["dataHomeRegion"] != scope.region
            || natural(&creator["routingRevision"])? == 0
        {
            return Err(Error::Scope);
        }
        instant(text(&creator["dataHomeAssignedAt"])?)?;
        source_role(scope, self.actor_id, creator, &current.access)?.ok_or(Error::Scope)
    }

    pub(super) fn session<'a, G>(&'a self, current: &'a Current<G>) -> Command<Session<'a>> {
        let row = current.journal.as_ref().ok_or_else(|| Failure::Refused {
            status: 404,
            code: "upload_not_found".into(),
        })?;
        let session = Session::read(self.scope, row)?;
        if session.file_id() != self.file_id
            || row["dataHomeAssignedAt"] != current.creator["dataHomeAssignedAt"]
            || row["routingRevision"] != current.creator["routingRevision"]
        {
            return Err(Error::Scope.into());
        }
        session
            .verify_file(&current.file)
            .map_err(|_| refused("upload_source_conflict"))?;
        Ok(session)
    }

    fn create<G>(
        &self,
        current: &Current<G>,
        checksum: &str,
        ms: i64,
        duration: i64,
    ) -> Command<Value> {
        let file = &current.file;
        let creator = &current.creator;
        let scope = self.scope;
        if file["uploadState"] != "pending" || !file["cancellation"].is_null() {
            return Err(refused("upload_not_pending"));
        }
        if file["storageKey"] != scope.object_key(self.file_id)? {
            return Err(refused("upload_legacy_storage"));
        }
        let object = json!({"bucket":scope.bucket,"key":file["storageKey"],"contentType":file["mimeType"],
            "byteLength":file["sizeBytes"],"checksum":checksum,"scope":"private"});
        let at = iso(ms)?;
        let expires = iso(ms.checked_add(duration).ok_or(Error::InvalidRecord)?)?;
        let value = json!({"schemaVersion":1,"fileId":self.file_id,"creatorId":scope.creator,
             "actorId":self.actor_id,"createdAt":at,"expiresAt":expires,
             "requestHash":evidence(&json!([self.file_id,scope.creator,self.actor_id,object])),
             "object":object,"phase":"prepared","reservation":"pending"});
        let row = json!({"id":scope.journal_id(self.file_id)?,"instanceId":scope.instance,
            "homeCellId":scope.cell,"dataHomeRegion":scope.region,
            "dataHomeAssignedAt":creator["dataHomeAssignedAt"],"routingRevision":creator["routingRevision"],
            "namespace":NS,"scopeId":scope.creator,"key":self.file_id,"value":value,
            "revision":1,"createdAt":at,"updatedAt":at});
        Session::read(scope, &row)?
            .verify_file(file)
            .map_err(|_| refused("upload_source_conflict"))?;
        Ok(row)
    }
}

pub(super) async fn settle(host: &impl UploadStore, s: &Session<'_>) -> Result<bool> {
    let Some(input) = s.settlement()? else {
        return Ok(false);
    };
    match host.settle(s, &input).await {
        Ok(()) => Ok(false),
        Err(Error::AccountingPending) => Ok(true),
        Err(e) => Err(e),
    }
}

async fn close(
    host: &impl Host,
    s: &Session<'_>,
    clock: &impl Fn() -> i64,
) -> Result<(Value, bool)> {
    let row = lifecycle::close(host, s.scope(), s.record().clone(), clock).await?;
    let closed = Session::read(s.scope(), &row)?;
    let pending = settle(host, &closed).await?;
    Ok((row, pending))
}

fn open(phase: Phase) -> Command<()> {
    match phase {
        Phase::Sealed => Err(refused("upload_closed")),
        Phase::Closing => Err(refused("upload_recovery_pending")),
        Phase::Retained => Err(refused("upload_retained")),
        _ => Ok(()),
    }
}

/// Start or replay a capability. Only definite conditional conflicts re-enter
/// this loop. A failed provider acknowledgement leaves its durable identity
/// intact for reconciliation by the same owner.
pub async fn initiate(
    host: &impl Host,
    actor: Actor<'_>,
    checksum: &str,
    duration_ms: i64,
    clock: impl Fn() -> i64,
) -> Command<Issued> {
    initiate_detailed(host, actor, checksum, duration_ms, clock)
        .await
        .map_err(Failure::from)
}

/// A plan may use the same public reason for reservation and admission.
/// Preserve the failing step for hosts that present different recovery advice.
#[derive(Debug, PartialEq, Eq)]
pub enum InitiationFailure {
    QuotaDenied(String),
    AdmissionDenied(String),
    Other(Failure),
}
impl From<Failure> for InitiationFailure {
    fn from(failure: Failure) -> Self {
        Self::Other(failure)
    }
}
impl From<Error> for InitiationFailure {
    fn from(source: Error) -> Self {
        Self::Other(source.into())
    }
}
impl From<InitiationFailure> for Failure {
    fn from(error: InitiationFailure) -> Self {
        match error {
            InitiationFailure::Other(failure) => failure,
            InitiationFailure::QuotaDenied(code) | InitiationFailure::AdmissionDenied(code) => {
                Self::Refused { status: 403, code }
            }
        }
    }
}

/// Same journal and effects as [`initiate`], retaining the stage of a denial.
pub async fn initiate_detailed(
    host: &impl Host,
    actor: Actor<'_>,
    checksum: &str,
    duration_ms: i64,
    clock: impl Fn() -> i64,
) -> std::result::Result<Issued, InitiationFailure> {
    actor.validate()?;
    if !valid_digest(&json!(checksum)) {
        return Err(Failure::Refused {
            status: 400,
            code: "upload_checksum_required".into(),
        }
        .into());
    }
    if !(1..=MAX_LIFETIME_MS).contains(&duration_ms) {
        return Err(Error::InvalidRecord.into());
    }
    // At most three forward transitions and five failed conditional checks.
    let mut conflicts = 0;
    let mut reservation = None;
    for _ in 0..8 {
        if conflicts >= 5 {
            break;
        }
        let current = host.observe(actor).await?;
        actor.check(&current)?;
        if current.journal.is_none() {
            if reservation.is_some() {
                return Err(Error::Conflict.into());
            }
            let row = actor.create(&current, checksum, clock(), duration_ms)?;
            if !host
                .commit(current.guard, None, Change::Create(&row))
                .await?
            {
                conflicts += 1;
            }
            continue;
        }
        let s = actor.session(&current)?;
        let v = s.value();
        if v["actorId"] != actor.actor_id || v["object"]["checksum"] != checksum {
            return Err(refused("upload_identity_conflict").into());
        }
        if current.file["uploadState"] == "cancelled" || !current.file["cancellation"].is_null() {
            return Err(refused("upload_cancelled").into());
        }
        let complete = s.phase() == Phase::Completed;
        let expires = instant(text(&v["expiresAt"])?)?;
        if s.phase() == Phase::Closing
            || matches!(s.phase(), Phase::Prepared | Phase::Issued) && expires <= clock()
        {
            let (latest, _) = close(host, &s, &clock).await?;
            open(Session::read(actor.scope, &latest)?.phase())?;
            continue;
        }
        open(s.phase())?;
        if (complete && current.file["uploadState"] != "ready")
            || (!complete && current.file["uploadState"] != "pending")
        {
            return Err(refused("upload_not_pending").into());
        }
        let mut policy = None;
        if !complete {
            let identity = json!({"creatorId":actor.scope.creator,"operation":"upload.original","idempotencyKey":s.accounting_key()});
            let mut request = identity.clone();
            request["storageBytesDelta"] = v["object"]["byteLength"].clone();
            let binding = json!([v["requestHash"], v["createdAt"], v["expiresAt"], request]);
            if let Some(previous) = &reservation {
                if previous != &binding {
                    return Err(Error::Conflict.into());
                }
            } else {
                if let Decision::Deny(reason) = host.reserve(&request).await? {
                    close(host, &s, &clock).await?;
                    return Err(InitiationFailure::QuotaDenied(denial_code(
                        reason,
                        "upload_quota_denied",
                    )));
                }
                reservation = Some(binding);
            }
            if v["reservation"] == "pending" {
                let mut next = v.clone();
                next["reservation"] = json!("reserved");
                if !host
                    .commit(current.guard, None, Change::Replace(&next))
                    .await?
                {
                    conflicts += 1;
                }
                continue;
            }
            policy = Some(match host.admission(&identity).await? {
                Decision::Allow(guard) => guard,
                Decision::Deny(reason) => {
                    close(host, &s, &clock).await?;
                    return Err(InitiationFailure::AdmissionDenied(denial_code(
                        reason,
                        "upload_admission_denied",
                    )));
                }
            });
            if s.phase() == Phase::Prepared {
                if clock() >= expires {
                    continue;
                }
                let provider = host
                    .issue(&json!({"object":v["object"],"checksumAlgorithm":"sha256",
                    "expiresAt":v["expiresAt"],"idempotencyKey":s.record()["id"]}))
                    .await?;
                let mut next = s.record().clone();
                next["value"]["phase"] = json!("issued");
                next["value"]["provider"] = provider;
                Session::read(actor.scope, &next)?;
                if clock() >= expires {
                    continue;
                }
                if !host
                    .commit(current.guard, policy, Change::Replace(&next["value"]))
                    .await?
                {
                    conflicts += 1;
                }
                continue;
            }
        }
        let usage_pending = settle(host, &s).await?;
        let upload = v.get("provider").ok_or(Error::InvalidRecord)?.clone();
        let object = v.get("completedObject").cloned();
        if !host.commit(current.guard, policy, Change::Confirm).await? {
            conflicts += 1;
            continue;
        }
        if !complete && clock() >= expires {
            continue;
        }
        return Ok(Issued {
            file: current.file,
            upload,
            object,
            usage_pending,
            completed: complete,
        });
    }
    Err(Error::Conflict.into())
}

/// Cancellation belongs to an authorized source editor, even when someone
/// else initiated the upload. The audit and file change precede closure.
/// A racing physical completion is retained and accounted for.
pub async fn cancel(
    host: &impl Host,
    actor: Actor<'_>,
    expected_revision: u64,
    clock: impl Fn() -> i64,
) -> Command<Outcome> {
    actor.validate()?;
    let current = host.observe(actor).await?;
    let role = actor.check(&current)?;
    let s = actor.session(&current)?;
    let file = &current.file;
    if file["uploadState"] == "ready" {
        return Err(refused("upload_already_completed"));
    }
    let mut next = file.clone();
    let audit;
    let change = if file["uploadState"] == "cancelled" {
        if text(&file["cancellation"]["requestedByUserId"]).is_err() {
            return Err(Error::InvalidRecord.into());
        }
        instant(text(&file["cancellation"]["requestedAt"])?)?;
        Change::Confirm
    } else {
        if file["uploadState"] != "pending"
            || file["revision"] != expected_revision
            || expected_revision >= MAX_SAFE
            || !file["cancellation"].is_null()
        {
            return Err(refused("upload_revision_conflict"));
        }
        let at = iso(clock())?;
        let revision = expected_revision + 1;
        next["uploadState"] = json!("cancelled");
        next["downloadable"] = json!(false);
        next["revision"] = json!(revision);
        next["updatedAt"] = json!(at);
        next["cancellation"] = json!({"requestedAt":at,"requestedByUserId":actor.actor_id});
        audit = json!({"auditId":format!("source-cancelled-{}",evidence(&json!([s.record()["id"],revision]))),
            "actorUserId":actor.actor_id,"actorRole":role,"action":"source_file.upload.cancelled","createdAt":at,
            "detail":{"fileId":actor.file_id,"creatorId":actor.scope.creator,"revision":revision,"uploadState":"cancelled"}});
        Change::Cancel {
            file: &next,
            audit: &audit,
        }
    };
    let prior = s.record().clone();
    if !host.commit(current.guard, None, change).await? {
        return Err(Error::Conflict.into());
    }
    let session = Session::read(actor.scope, &prior)?;
    let latest = lifecycle::reload(host, &session).await?;
    let (row, usage_pending) = close(host, &Session::read(actor.scope, &latest)?, &clock).await?;
    // The actor can lose access during a physical operation. Persist the
    // outcome first, then fence disclosure on the same file and journal.
    let after = host.observe(actor).await?;
    actor.check(&after)?;
    let closed = actor.session(&after)?;
    if closed.record() != &row || after.file != next {
        return Err(Error::Conflict.into());
    }
    let state = match closed.phase() {
        Phase::Sealed => State::Sealed,
        Phase::Retained => State::Retained,
        _ => return Err(Error::Conflict.into()),
    };
    let object = closed.value().get("completedObject").cloned();
    if !host.commit(after.guard, None, Change::Confirm).await? {
        return Err(Error::Conflict.into());
    }
    Ok(Outcome {
        file: after.file,
        state,
        object,
        usage_pending,
    })
}
