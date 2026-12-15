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

async fn descriptor<F: Files>(
    ctx: &F,
    actor: &str,
    file: &Value,
    clock: impl Fn() -> i64,
) -> Result<Response<F::Stream>> {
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
    Ok(Response::json(201, result))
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
    descriptor(ctx, actor, file, clock).await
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
        || size > ctx.maximum_bytes()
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
        let maximum = if ctx.local() {
            ctx.maximum_bytes()
        } else {
            5 * GIB
        };
        return Err(invalid(&format!(
            "Choose a non-empty file of at most {maximum} bytes with a valid media type."
        )));
    }
    if let Some(id) = work
        && view.work.as_ref().is_none_or(|w| {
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
    let id = Uuid::new_v4().to_string();
    let at = timestamp(clock())?;
    let mut common = json!({"fileId":id,"creatorId":scope.creator,"originalFilename":name,"mimeType":mime,"sizeBytes":size,
        "checksumSha256":checksum,"storageKey":scope.object_key(&id)?,"sourceKind":kind(mime),"downloadable":false,
        "premium":false,"restricted":false,"revision":1,"uploadState":"pending","createdAt":at,"updatedAt":at});
    if let Some(work) = work {
        common["metadata"] = json!({"publishingWorkId":work});
    }
    let file = ctx.model(&common)?;
    if file["checksumSha256"] != checksum {
        return Err(invalid(
            "The original host must retain its precommitted checksum.",
        ));
    }
    check_file(scope, &file, Some(&id))?;
    if !file["cancellation"].is_null()
        || common
            .as_object()
            .unwrap()
            .iter()
            .any(|(k, v)| file.get(k) != Some(v))
    {
        return Err(Error::Unavailable);
    }
    let audit = json!({"auditId":Uuid::new_v4().to_string(),"actorUserId":actor,"actorRole":if view.permission==Permission::Admin{"admin"}else{"creator"},
        "action":"source_file.upload.prepared","createdAt":at,"detail":{"fileId":id,"creatorId":scope.creator,"revision":1,"uploadState":"pending","downloadable":false}});
    ctx.stage(view.guard, &file, &audit).await?;
    descriptor(ctx, actor, &file, clock).await
}
