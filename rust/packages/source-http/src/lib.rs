//! Authenticated, transport-independent Studio source file routes.
//! Bind one host to a trusted request and a single tenant and home cell.
//! Signed URLs and upload journals are never diagnostic fields.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use ubeeq_source_uploads::{
    Error as StoreError, Phase, Scope, Session,
    admission::{self, Actor, Change, Failure, State},
    completion,
};
use ubeeq_storage::original_stream::{ObjectStream, VerifiedStream};
use uuid::Uuid;

mod intake;
pub use intake::{Prepared, Stage, staged_upload};
mod transfer;
pub use transfer::CheckedBody;

const MAX_SAFE: u64 = 9_007_199_254_740_991;
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Limits {
    pub maximum_json: usize,
    pub maximum_proxy: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            maximum_json: 32 * 1024,
            maximum_proxy: 64 * 1024 * 1024,
        }
    }
}

/// Preserve the raw path and first query value. The authenticated session,
/// tenant, home, actor and storage configuration never come from this struct.
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub creator_query: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub content_length: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    List,
    Upload,
    Complete,
    Cancel,
    Download,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read,
    Edit,
    Admin,
}
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Creator(&'a str),
    File(&'a str),
}

pub enum Body<S: ObjectStream> {
    Json(Value),
    Stream(VerifiedStream<S>),
    Empty,
}
pub struct Response<S: ObjectStream> {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Body<S>,
}
impl<S: ObjectStream> Response<S> {
    fn new(status: u16, body: Body<S>) -> Self {
        Self {
            status,
            body,
            headers: BTreeMap::from([
                ("cache-control".into(), "private, no-store".into()),
                ("x-content-type-options".into(), "nosniff".into()),
            ]),
        }
    }
    fn json(status: u16, value: Value) -> Self {
        let mut result = Self::new(status, Body::Json(value));
        result.headers.insert(
            "content-type".into(),
            "application/json; charset=utf-8".into(),
        );
        result
    }
}

/// A sanitized, fixed response from a trusted host. Storage or provider
/// diagnostics, caller text and opaque identifiers must never be copied here.
#[derive(Debug)]
pub enum Error {
    Public {
        status: u16,
        code: String,
        message: String,
    },
    /// Only definite collisions during the read-only completion preflight.
    ReadConflict,
    Unavailable,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn public(status: u16, code: &str, message: &str) -> Self {
        Self::Public {
            status,
            code: code.to_owned(),
            message: message.to_owned(),
        }
    }
    fn response<S: ObjectStream>(self) -> Response<S> {
        let (status, code, message) = match self {
            Self::Public {
                status,
                code,
                message,
            } if (400..=599).contains(&status) => (status, code, message),
            Self::ReadConflict => (
                409,
                "upload_source_conflict".into(),
                "Original metadata changed. Retry shortly.".into(),
            ),
            _ => (
                503,
                "original_access_unavailable".into(),
                "Original access is unavailable.".into(),
            ),
        };
        Response::json(status, json!({"code":code,"message":message}))
    }
}

#[allow(async_fn_in_trait)]
pub trait Incoming {
    /// Supply bounded chunks and close on drop. The handler never requests
    /// a chunk before it authenticates, or for an unclaimed route.
    async fn next(&mut self) -> Result<Option<Vec<u8>>>;
}

/// A fresh host snapshot after checking account, holds and operation-specific
/// policy. The guard covers its scope, current actor authority, file records,
/// journal and any referenced Work. On intake the file list must be empty.
pub struct View<G> {
    pub guard: G,
    pub actor: String,
    pub permission: Permission,
    pub files: Vec<Value>,
    pub journal: Option<Value>,
    pub work: Option<Value>,
}

pub enum Delivery<S: ObjectStream> {
    /// A host-generated, short-lived attachment response for the same
    /// immutable version. Never include provider credentials.
    Link {
        url: String,
        expires_at: String,
    },
    Stream(S),
}

#[allow(async_fn_in_trait)]
pub trait Files: completion::Host {
    type Stream: ObjectStream;
    fn scope(&self) -> Scope<'_>;
    fn maximum_bytes(&self) -> u64;
    fn local(&self) -> bool;
    async fn verify_storage(&self) -> Result<()>;
    /// Validate the session again, including scope and safety policy. Check
    /// read authority for list/download and edit authority for all mutations.
    async fn access(
        &self,
        actor: &str,
        operation: Operation,
        file: Option<&str>,
        work: Option<&str>,
    ) -> Result<View<Self::Guard>>;
    /// Append host-only fields without dropping or changing common fields.
    fn model(&self, file: &Value) -> Result<Value> {
        Ok(file.clone())
    }
    /// Condition on the complete view, Work status and source absence.
    /// Insert the new file and append its audit together, before signing.
    async fn stage(&self, guard: Self::Guard, file: &Value, audit: &Value) -> Result<()>;
    /// Use the captured journal's private conditional capability. Consume
    /// through verified EOF. Never replay after an uncertain outcome.
    async fn accept<B: Incoming>(
        &self,
        session: &Session<'_>,
        body: &mut CheckedBody<'_, B>,
    ) -> Result<()>;
    /// Open the exact private version or sign it for attachment delivery
    /// for at most 60 seconds. The host owns the origin allowlist.
    async fn download(&self, receipt: &Value, expires_at_ms: i64)
    -> Result<Delivery<Self::Stream>>;
}

pub struct Home<'a> {
    pub instance: &'a str,
    pub tenant: &'a str,
    pub cell: &'a str,
    pub region: &'a str,
}
#[allow(async_fn_in_trait)]
pub trait Host {
    type Stream: ObjectStream;
    type Context<'a>: Files<Stream = Self::Stream>
    where
        Self: 'a;
    /// Return only a server-verified session in the host session shape.
    /// Reject untrusted tokens before any request body or repository read.
    async fn authenticate(&self) -> Result<Value>;
    fn home(&self) -> Home<'_>;
    fn now_ms(&self) -> i64;
    async fn resolve(&self, actor: &str, target: Target<'_>) -> Result<Self::Context<'_>>;
    async fn directory(&self, actor: &str) -> Result<Vec<Self::Context<'_>>>;
}

fn invalid(message: &str) -> Error {
    Error::public(400, "invalid_input", message)
}
fn not_pending(message: &str) -> Error {
    Error::public(409, "upload_not_pending", message)
}
fn denied() -> Error {
    Error::public(
        403,
        "creator_access_denied",
        "Current Creator access is required.",
    )
}
fn conflict() -> Error {
    Error::public(
        409,
        "upload_source_conflict",
        "Original upload metadata changed. Reconcile the stored original before continuing.",
    )
}
fn missing() -> Error {
    Error::public(404, "file_not_found", "Original file was not found.")
}
fn missing_receipt() -> Error {
    Error::public(
        409,
        "original_unavailable",
        "The completed original receipt is unavailable.",
    )
}
fn legacy() -> Error {
    Error::public(
        503,
        "original_legacy_driver_required",
        "This retained original requires its existing storage driver. Its location has been preserved.",
    )
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Scope => denied(),
            StoreError::Conflict => conflict(),
            _ => Self::Unavailable,
        }
    }
}
impl From<Failure> for Error {
    fn from(e: Failure) -> Self {
        let (status, code) = match e {
            Failure::Store(source) => return source.into(),
            Failure::Refused { status, code } => (status, code),
        };
        let message = match code.as_str() {
            "upload_not_found" => "This original has no owned upload session.",
            "upload_source_conflict" => return conflict(),
            "upload_closed" => "This original upload was closed. Prepare a new upload.",
            "upload_recovery_pending" => "This original upload is being recovered. Retry shortly.",
            "upload_retained" => "Original bytes are saved and await authorized recovery.",
            "upload_checksum_required" => {
                "Compute the original SHA-256 checksum before starting its upload."
            }
            "upload_identity_conflict" if status == 403 => {
                "The original upload must be completed by its initiating actor."
            }
            "upload_identity_conflict" => {
                "This original upload belongs to a different request or actor."
            }
            "upload_legacy_storage" => {
                "This original requires its existing storage driver. Its stored location has been preserved."
            }
            "upload_cancelled" => "This original upload was cancelled.",
            "upload_already_completed" => "Completed originals cannot be cancelled.",
            "upload_revision_conflict" => "Original upload changed. Refresh before cancelling.",
            "upload_not_issued" => "The original upload capability has not been issued.",
            "upload_not_pending" => "This original upload is cancelled or closed.",
            _ if status == 403 => "This original completion is currently unavailable.",
            _ => "This original upload is currently unavailable.",
        };
        Self::public(status, &code, message)
    }
}

fn positive(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| *n > 0 && *n <= MAX_SAFE)
        .ok_or(Error::Unavailable)
}
fn validate_context(host: &impl Host, ctx: &impl Files, creator: Option<&str>) -> Result<()> {
    let scope = ctx.scope();
    scope.validate()?;
    let home = host.home();
    if scope.tenant != home.tenant
        || scope.instance != home.instance
        || scope.region != home.region
        || scope.cell != home.cell
        || creator.is_some_and(|id| scope.creator != id)
    {
        return Err(Error::public(
            403,
            "creator_scope_conflict",
            "Original Creator scope does not match.",
        ));
    }
    let maximum = ctx.maximum_bytes();
    if maximum == 0 || maximum > MAX_SAFE || (!ctx.local() && maximum > 5 * GIB) {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn check_file(scope: Scope<'_>, file: &Value, id: Option<&str>) -> Result<()> {
    if file["creatorId"] != scope.creator
        || file.get("tenantId").is_some_and(|t| *t != scope.tenant)
        || file["fileId"]
            .as_str()
            .is_none_or(|s| s.is_empty() || id.is_some_and(|k| s != k))
    {
        return Err(denied());
    }
    Ok(())
}

async fn access<F: Files>(
    ctx: &F,
    actor: &str,
    op: Operation,
    id: Option<&str>,
    work: Option<&str>,
) -> Result<View<F::Guard>> {
    let view = ctx.access(actor, op, id, work).await?;
    if view.actor != actor
        || (!matches!(op, Operation::List | Operation::Download)
            && view.permission == Permission::Read)
    {
        return Err(denied());
    }
    if id.is_some() && view.files.is_empty() {
        return Err(missing());
    }
    if op != Operation::List && view.files.len() != usize::from(id.is_some()) {
        return Err(Error::Unavailable);
    }
    let mut seen = HashSet::new();
    for file in &view.files {
        check_file(ctx.scope(), file, id)?;
        if !seen.insert(file["fileId"].as_str().unwrap()) {
            return Err(Error::Unavailable);
        }
    }
    Ok(view)
}

async fn confirm<F: Files>(ctx: &F, guard: F::Guard) -> Result<()> {
    if ctx.commit(guard, None, Change::Confirm).await? {
        Ok(())
    } else {
        Err(Error::ReadConflict)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route<'a> {
    List,
    Create,
    File(&'a str, &'a str),
}
fn route<'a>(request: &Request<'a>) -> Option<Route<'a>> {
    let path = request
        .path
        .strip_prefix("/api/")
        .or_else(|| request.path.strip_prefix('/'))?;
    match (request.method, path) {
        ("GET", "studio/files") => return Some(Route::List),
        ("POST", "studio/files/uploads") => return Some(Route::Create),
        _ => (),
    }
    let rest = path.strip_prefix("studio/files/")?;
    let (file, action) = rest.strip_suffix('/').unwrap_or(rest).split_once('/')?;
    if file.is_empty() {
        return None;
    }
    matches!(
        (request.method, action),
        ("GET", "download")
            | ("PUT", "local-upload")
            | ("POST", "upload-url" | "cancel" | "complete")
    )
    .then_some(Route::File(file, action))
}
pub fn handles(request: &Request<'_>) -> bool {
    route(request).is_some()
}

fn identity(raw: &str) -> Result<String> {
    let bad = || invalid("Choose a valid original identity.");
    let mut bytes = raw.bytes();
    let mut id = String::new();
    while let Some(b) = bytes.next() {
        let digit = |b: u8| (b as char).to_digit(16).ok_or_else(bad);
        let b = if b == b'%' {
            (16 * digit(bytes.next().ok_or_else(bad)?)? + digit(bytes.next().ok_or_else(bad)?)?)
                as u8
        } else {
            b
        };
        if id.len() == 200
            || !(b.is_ascii_alphanumeric() || (!id.is_empty() && b"._-".contains(&b)))
        {
            return Err(bad());
        }
        id.push(b as char);
    }
    if id.is_empty() {
        return Err(bad());
    }
    Ok(id)
}

fn secure_url(url: &str) -> bool {
    url.starts_with("https://")
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        && url::Url::parse(url).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        })
}

async fn object(body: &mut impl Incoming, limit: usize) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::public(
                413,
                "payload_too_large",
                "The original transfer exceeds its admitted byte allowance.",
            ));
        }
        bytes.extend(chunk);
    }
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    let mut value = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| Error::public(400, "invalid_json", "A JSON object is required."))?;
    // JSON numbers such as 2.0 and 2e0 pass Number.isSafeInteger.
    for field in ["sizeBytes", "expectedRevision"] {
        if let Some(v) = value.get_mut(field)
            && v.is_f64()
            && let Some(number) = v.as_f64()
            && number.fract() == 0.0
            && number.abs() <= MAX_SAFE as f64
        {
            *v = json!(number as i64);
        }
    }
    Ok(value)
}

fn subject(session: &Value, now: i64) -> Result<&str> {
    let bad = || {
        Error::public(
            401,
            "authentication_invalid",
            "A verified, unexpired session is required.",
        )
    };
    let subject = &session["subject"];
    let id = subject["id"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(bad)?;
    let roles = subject["roles"].as_array().ok_or_else(bad)?;
    let expires = session["expiresAt"]
        .as_str()
        .and_then(|s| ubeeq_ecmascript_date::parse(s, &ubeeq_ecmascript_date::Utc))
        .ok_or_else(bad)?;
    if !expires.is_finite() || expires <= now as f64 {
        return Err(bad());
    }
    if subject["accountScope"] == "customer_account"
        || roles.iter().any(|r| r == "customer_account")
    {
        return Err(Error::public(
            403,
            "creator_access_denied",
            "Customer accounts do not have creator access.",
        ));
    }
    Ok(id)
}

async fn existing<'h, H: Host>(
    host: &'h H,
    actor: &str,
    id: &str,
    op: Operation,
) -> Result<(
    H::Context<'h>,
    View<<H::Context<'h> as admission::Host>::Guard>,
)> {
    let ctx = host.resolve(actor, Target::File(id)).await?;
    validate_context(host, &ctx, None)?;
    let view = access(&ctx, actor, op, Some(id), None).await?;
    Ok((ctx, view))
}

/// A miss does not authenticate or touch the body. Return directly to the
/// surrounding transport. Once claimed, every response is private and no-store.
pub async fn handle<H: Host>(
    host: &H,
    request: &Request<'_>,
    body: &mut impl Incoming,
    limits: Limits,
) -> Option<Response<H::Stream>> {
    let route = route(request)?;
    Some(
        dispatch(host, request, body, limits, route)
            .await
            .unwrap_or_else(Error::response),
    )
}

async fn dispatch<H: Host>(
    host: &H,
    request: &Request<'_>,
    body: &mut impl Incoming,
    limits: Limits,
    route: Route<'_>,
) -> Result<Response<H::Stream>> {
    if !(1..=1024 * 1024).contains(&limits.maximum_json)
        || !(1..=MAX_SAFE).contains(&limits.maximum_proxy)
    {
        return Err(Error::Unavailable);
    }
    let session = host.authenticate().await?;
    let actor_id = subject(&session, host.now_ms())?;
    let input = if request.method == "POST" {
        object(body, limits.maximum_json).await?
    } else {
        Value::Null
    };
    let clock = || host.now_ms();
    let (raw, action) = match route {
        Route::List => {
            let query = request.creator_query.filter(|q| !q.is_empty());
            let contexts = if let Some(id) = query {
                vec![host.resolve(actor_id, Target::Creator(id)).await?]
            } else {
                host.directory(actor_id).await?
            };
            let mut files = Vec::new();
            let mut seen = HashSet::new();
            for ctx in contexts {
                validate_context(host, &ctx, query)?;
                if !seen.insert(ctx.scope().creator.to_owned()) {
                    return Err(Error::Unavailable);
                }
                let view = access(&ctx, actor_id, Operation::List, None, None).await?;
                confirm(&ctx, view.guard).await?;
                files.extend(view.files);
            }
            return Ok(Response::json(200, Value::Array(files)));
        }
        Route::Create => {
            let creator = intake::creator(&input)?;
            let ctx = host.resolve(actor_id, Target::Creator(creator)).await?;
            validate_context(host, &ctx, Some(creator))?;
            return intake::create(&ctx, actor_id, &input, clock).await;
        }
        Route::File(id, action) => (id, action),
    };
    let id = identity(raw)?;
    let op = match action {
        "download" => Operation::Download,
        "complete" => Operation::Complete,
        "cancel" => Operation::Cancel,
        _ => Operation::Upload,
    };
    let mut conflicts = 0;
    // Confirm the metadata snapshot before leaving the read-only phase.
    // A retry must never repeat authentication, body reads or physical work.
    let (ctx, file) = loop {
        let snapshot = async {
            let (ctx, view) = existing(host, actor_id, &id, op).await?;
            if view.files[0]["storageKey"] != ctx.scope().object_key(&id)? {
                return Err(legacy());
            }
            Ok((ctx, view))
        }
        .await;
        let result = match snapshot {
            Ok((ctx, view)) => {
                let actor = Actor {
                    scope: ctx.scope(),
                    actor_id,
                    file_id: &id,
                };
                match action {
                    "local-upload" => {
                        return transfer::upload(
                            &ctx,
                            actor,
                            view,
                            request,
                            body,
                            limits.maximum_proxy,
                            clock,
                        )
                        .await;
                    }
                    "download" => return transfer::download(&ctx, actor, view, clock).await,
                    _ => confirm(&ctx, view.guard)
                        .await
                        .map(|_| (ctx, view.files.into_iter().next().unwrap())),
                }
            }
            Err(e) => Err(e),
        };
        match result {
            Err(Error::ReadConflict) if op == Operation::Complete && conflicts < 4 => {
                conflicts += 1
            }
            result => break result?,
        }
    };
    let actor = Actor {
        scope: ctx.scope(),
        actor_id,
        file_id: &id,
    };
    match action {
        "upload-url" => intake::resume(&ctx, actor_id, &input, &file, clock).await,
        "complete" => {
            let result = completion::complete(&ctx, actor, conflicts > 0).await?;
            if result.state != State::Completed {
                return Err(Error::public(
                    409,
                    "original_recovery_pending",
                    "Original bytes are retained and await authorized finalization.",
                ));
            }
            Ok(Response::json(200, result.file))
        }
        "cancel" => {
            let revision = input["expectedRevision"]
                .as_i64()
                .filter(|n| n.unsigned_abs() <= MAX_SAFE)
                .ok_or_else(|| invalid("The current original revision is required."))?;
            let result = admission::cancel(
                &ctx,
                actor,
                u64::try_from(revision).unwrap_or(u64::MAX),
                clock,
            )
            .await?;
            Ok(Response::json(
                200,
                json!({"file":result.file,"cleanup":if result.state==State::Sealed{"sealed"}else{"retained"},"usagePending":result.usage_pending}),
            ))
        }
        _ => Err(Error::Unavailable),
    }
}
