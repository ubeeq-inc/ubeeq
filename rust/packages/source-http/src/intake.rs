use super::*;

fn shape(input: &Value) -> Result<()> {
    if input.as_object().is_none_or(|o| {
        o.keys().any(|k| {
            !matches!(
                k.as_str(),
                "creatorId"
                    | "originalFilename"
                    | "mimeType"
                    | "sizeBytes"
                    | "checksumSha256"
                    | "publishingWorkId"
            )
        })
    }) {
        return Err(invalid(
            "Upload location and identity are assigned by the server.",
        ));
    }
    Ok(())
}

pub(super) fn creator(input: &Value) -> Result<&str> {
    shape(input)?;
    input["creatorId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("creatorId is required."))
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}
fn mime_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&c))
}
fn kind(mime: &str) -> &'static str {
    if mime.starts_with("video/") {
        "video"
    } else if mime.starts_with("audio/") {
        "audio"
    } else if mime.starts_with("image/") {
        "image"
    } else if mime == "application/pdf" || mime.starts_with("text/") {
        "document"
    } else {
        "other"
    }
}

fn timestamp(now: i64) -> Result<String> {
    let t = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)
        .map_err(|_| Error::Unavailable)?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    ))
}

/// Issue or resume the upload through the same current authorization,
/// reservation and journal as the standalone file route. Only invoke
/// after the entire parent transaction has committed. The admission
/// handler re-reads the file and does not trust a client-supplied model.
pub async fn staged_upload<F: Files>(
    ctx: &F,
    actor: &str,
    file: &Value,
    clock: impl Fn() -> i64,
) -> Result<Value> {
    check_file(ctx.scope(), file, None)?;
    if actor.trim().is_empty() {
        return Err(denied());
    }
    let file_id = file["fileId"].as_str().ok_or(Error::Unavailable)?;
    let checksum = file["checksumSha256"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("checksumSha256 is required."))?;
    let issued = admission::initiate_detailed(
        ctx,
        Actor {
            scope: ctx.scope(),
            actor_id: actor,
            file_id,
        },
        checksum,
        admission::MAX_LIFETIME_MS,
        clock,
    )
    .await
    .map_err(|failure| match failure {
        admission::InitiationFailure::QuotaDenied(code) => Error::public(
            403,
            &code,
            "The original exceeds the current storage allowance or is unavailable.",
        ),
        admission::InitiationFailure::AdmissionDenied(code) => {
            Error::public(403, &code, "This original upload is currently unavailable.")
        }
        admission::InitiationFailure::Other(error) => Error::from(error),
    })?;
    let upload = issued.upload;
    let mut result =
        json!({"file":issued.file,"expiresAt":upload["expiresAt"],"completed":issued.completed});
    let parts = upload.get("parts").and_then(Value::as_array);
    if let Some(parts) = parts.filter(|p| !p.is_empty()) {
        if parts.len() != 1 || parts[0]["partNumber"] != 1 {
            return Err(Error::public(
                503,
                "upload_multipart_required",
                "This original requires a multipart uploader.",
            ));
        }
        let part = &parts[0];
        if !part["url"].as_str().is_some_and(secure_url) {
            return Err(Error::Unavailable);
        }
        let headers = part.get("headers").cloned().unwrap_or_else(|| json!({}));
        if headers.as_object().is_none_or(|o| {
            o.iter().any(|(k, v)| {
                k.is_empty()
                    || k.chars().any(char::is_control)
                    || v.as_str().is_none_or(|s| s.chars().any(char::is_control))
            })
        }) {
            return Err(Error::Unavailable);
        }
        result["requiresAuth"] = json!(false);
        result["uploadUrl"] = part["url"].clone();
        result["requiredHeaders"] = headers;
    } else {
        result["requiresAuth"] = json!(true);
        result["uploadPath"] = json!(format!("/studio/files/{file_id}/local-upload"));
        result["requiredHeaders"] = json!({"Content-Type":"application/octet-stream"});
    }
    Ok(result)
}

pub(super) async fn resume<F: Files>(
    ctx: &F,
    actor: &str,
    input: &Value,
    file: &Value,
    clock: impl Fn() -> i64,
) -> Result<Response<F::Stream>> {
    shape(input)?;
    if input
        .get("creatorId")
        .is_some_and(|v| *v != file["creatorId"])
        || [
            "sizeBytes",
            "mimeType",
            "originalFilename",
            "checksumSha256",
        ]
        .iter()
        .any(|k| input.get(*k) != file.get(*k))
    {
        return Err(Error::public(
            409,
            "upload_source_conflict",
            "Choose the same original file to retry this upload.",
        ));
    }
    if file["uploadState"] != "pending" {
        return Err(not_pending("Only pending originals can resume an upload."));
    }
    ctx.verify_storage().await?;
    Ok(Response::json(
        201,
        staged_upload(ctx, actor, file, clock).await?,
    ))
}

pub(super) async fn create<F: Files>(
    ctx: &F,
    actor: &str,
    input: &Value,
    clock: impl Fn() -> i64,
) -> Result<Response<F::Stream>> {
    let scope = ctx.scope();
    let work = input["publishingWorkId"].as_str().filter(|s| !s.is_empty());
    let view = access(ctx, actor, Operation::Upload, None, work).await?;
    ctx.verify_storage().await?;
    let stage = Stage {
        scope,
        actor,
        permission: view.permission,
        work: view.work.as_ref(),
        maximum_bytes: ctx.maximum_bytes(),
        local: ctx.local(),
    };
    let prepared = stage.prepare(&Uuid::new_v4().to_string(), input, clock(), |file| {
        ctx.model(file)
    })?;
    ctx.stage(view.guard, &prepared.file, &prepared.audit)
        .await?;
    Ok(Response::json(
        201,
        staged_upload(ctx, actor, &prepared.file, clock).await?,
    ))
}

/// Trusted access facts for a new private original. A host composing a
/// larger command must read these in the same guarded snapshot as the
/// draft. The optional Work is the host's authorized projection, with
/// its canonical identifier in `id`. Never use client-supplied authority.
pub struct Stage<'a> {
    pub scope: Scope<'a>,
    pub actor: &'a str,
    pub permission: Permission,
    pub work: Option<&'a Value>,
    pub maximum_bytes: u64,
    pub local: bool,
}

/// Insert both records atomically with the draft. Neither record grants
/// permission to write bytes. Do not serialize the audit to the caller.
pub struct Prepared {
    pub file: Value,
    pub audit: Value,
}
impl Stage<'_> {
    /// Supply a server-generated ID, trusted clock in milliseconds and
    /// a host-only model projection. No journal or quota side effects.
    pub fn prepare(
        &self,
        id: &str,
        input: &Value,
        now: i64,
        model: impl FnOnce(&Value) -> Result<Value>,
    ) -> Result<Prepared> {
        let scope = self.scope;
        let actor = self.actor;
        if actor.trim().is_empty()
            || self.permission == Permission::Read
            || input.get("creatorId").is_some_and(|v| v != scope.creator)
        {
            return Err(denied());
        }
        let work = input["publishingWorkId"].as_str().filter(|s| !s.is_empty());
        let checksum = input["checksumSha256"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("checksumSha256 is required."))?;
        let size = input["sizeBytes"].as_u64().unwrap_or_default();
        if checksum.len() != 64
            || !checksum
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
            || size == 0
            || size > MAX_SAFE
            || size > self.maximum_bytes
        {
            return Err(invalid(
                "Choose a bounded original and its exact SHA-256 checksum.",
            ));
        }
        let name = trim(input["originalFilename"].as_str().unwrap_or_default());
        let mime = trim(
            input["mimeType"]
                .as_str()
                .unwrap_or("application/octet-stream"),
        );
        if name.is_empty()
            || name.encode_utf16().count() > 255
            || name.contains(['\r', '\n', '\0'])
            || !mime
                .split_once('/')
                .is_some_and(|(l, r)| mime_part(l) && mime_part(r))
        {
            let maximum = if self.local {
                self.maximum_bytes
            } else {
                5 * GIB
            };
            return Err(invalid(&format!(
                "Choose a non-empty file of at most {maximum} bytes with a valid media type."
            )));
        }
        if let Some(id) = work
            && self.work.is_none_or(|w| {
                w["id"] != id
                    || w["creatorId"] != scope.creator
                    || w.get("tenantId").is_some_and(|v| *v != scope.tenant)
                    || !w["deletedAt"].is_null()
                    || !w["archivedAt"].is_null()
            })
        {
            return Err(invalid(
                "Choose an available Work owned by this Creator Identity.",
            ));
        }
        let at = timestamp(now)?;
        let mut common = json!({"fileId":id,"creatorId":scope.creator,"originalFilename":name,"mimeType":mime,"sizeBytes":size,
        "checksumSha256":checksum,"storageKey":scope.object_key(id)?,"sourceKind":kind(mime),"downloadable":false,
        "premium":false,"restricted":false,"revision":1,"uploadState":"pending","createdAt":at,"updatedAt":at});
        if let Some(work) = work {
            common["metadata"] = json!({"publishingWorkId":work});
        }
        let file = model(&common)?;
        if file["checksumSha256"] != checksum {
            return Err(invalid(
                "The original host must retain its precommitted checksum.",
            ));
        }
        check_file(scope, &file, Some(id))?;
        if !file["cancellation"].is_null()
            || common
                .as_object()
                .unwrap()
                .iter()
                .any(|(k, v)| file.get(k) != Some(v))
        {
            return Err(Error::Unavailable);
        }
        let audit = json!({"auditId":Uuid::new_v4().to_string(),"actorUserId":actor,"actorRole":if self.permission==Permission::Admin{"admin"}else{"creator"},
        "action":"source_file.upload.prepared","createdAt":at,"detail":{"fileId":id,"creatorId":scope.creator,"revision":1,"uploadState":"pending","downloadable":false}});
        Ok(Prepared { file, audit })
    }
}

#[cfg(test)]
mod tests;
