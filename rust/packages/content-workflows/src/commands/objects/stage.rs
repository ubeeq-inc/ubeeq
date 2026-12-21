//! Stage an upload and the corresponding draft item as one write plan.
//! Only the host may issue a short-lived grant, after commit and a fresh
//! permission check. Keep the grant out of the draft, receipt and audit.
use super::*;

#[derive(Debug)]
pub struct Stage<'a> {
    edit: Edit<'a>,
    upload: &'a Value,
}

/// Keep the size limit in the host's error response.
#[derive(Debug, PartialEq, Eq)]
pub struct StageError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}
impl From<Error> for StageError {
    fn from(err: Error) -> Self {
        Self {
            status: err.status,
            code: err.code,
            message: err.message.into(),
        }
    }
}
type Outcome<T> = std::result::Result<T, StageError>;

/// The prefix comes from the authorized Creator and verified private
/// storage configuration. It ends in a slash. Never take it from JSON.
pub struct Intake<'a> {
    pub prefix: &'a str,
    pub max_bytes: u64,
    pub now: &'a str,
    pub draft: Option<&'a Value>,
    pub receipt: Option<&'a Value>,
    pub publishing_work: Option<&'a Value>,
    /// On replay require the same pending file. Otherwise the insert
    /// must condition on absence, even if this lookup found nothing.
    pub current_file: Option<&'a Value>,
}

fn unavailable_work() -> Error {
    invalid("Choose an available Work owned by this Creator Identity.")
}
fn stale_file() -> Error {
    conflict("This upload changed. Reload its current status before continuing.")
}
fn token(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
}
fn source_kind(mime: &str) -> &'static str {
    match mime.split_once('/').map(|(kind, _)| kind) {
        Some("image") => "image",
        Some("video") => "video",
        Some("audio") => "audio",
        Some("text") => "document",
        _ if mime == "application/pdf" => "document",
        _ => "other",
    }
}

/// Normalized private intake shared with hosts that prepare files directly.
pub struct Upload<'a> {
    name: &'a str,
    mime: &'a str,
    size: u64,
    checksum: Option<&'a str>,
    work: Option<&'a str>,
}
impl<'a> Upload<'a> {
    pub fn parse(upload: &'a Value, max_bytes: u64) -> Outcome<Self> {
        let name = blocks::trim(upload["originalFilename"].as_str().unwrap_or_default());
        let mime = blocks::trim(
            upload["mimeType"]
                .as_str()
                .unwrap_or("application/octet-stream"),
        );
        let size = upload["sizeBytes"]
            .as_f64()
            .filter(|s| s.fract() == 0.0 && (1.0..=max_bytes.min(MAX_REVISION) as f64).contains(s));
        if name.is_empty()
            || name.encode_utf16().count() > 255
            || name.contains(['\r', '\n', '\0'])
            || size.is_none()
            || !mime
                .split_once('/')
                .is_some_and(|(a, b)| token(a) && token(b))
        {
            return Err(StageError {
                status: 400,
                code: "invalid_input",
                message: format!(
                    "Choose a non-empty file of at most {max_bytes} bytes with a valid media type."
                ),
            });
        }
        let checksum = upload
            .get("checksumSha256")
            .map(|v| {
                v.as_str()
                    .filter(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    })
                    .ok_or_else(|| invalid("Choose the exact SHA-256 checksum of this original."))
            })
            .transpose()?;
        let work = if present(&upload["publishingWorkId"]) {
            Some(
                upload["publishingWorkId"]
                    .as_str()
                    .filter(|s| s.len() <= 2000 && !s.chars().any(char::is_control))
                    .ok_or_else(unavailable_work)?,
            )
        } else {
            None
        };
        Ok(Self {
            name,
            mime,
            size: size.ok_or_else(damaged)? as u64,
            checksum,
            work,
        })
    }
    pub fn work_id(&self) -> Option<&str> {
        self.work
    }
    pub fn validate_work(&self, scope: Scope<'_>, work: Option<&Value>) -> Result<()> {
        if let Some(id) = self.work {
            let work = work.ok_or_else(unavailable_work)?;
            if work["workId"] != id
                || work["creatorId"] != scope.creator
                || work["tenantId"] != scope.tenant
                || present(&work["deletedAt"])
                || present(&work["archivedAt"])
                || matches!(work["status"].as_str(), Some("archived" | "deleted"))
            {
                return Err(unavailable_work());
            }
        }
        Ok(())
    }
    // Build from the accepted fields only. The host owns the key namespace.
    fn pending(&self, scope: Scope<'_>, file_id: &str, prefix: &str, now: &str) -> Result<Value> {
        if now.is_empty()
            || prefix.is_empty()
            || !prefix.ends_with('/')
            || prefix[..prefix.len() - 1].split('/').any(|s| {
                s.is_empty()
                    || matches!(s, "." | "..")
                    || s.contains(['\\', '?', '#'])
                    || s.chars().any(char::is_control)
            })
        {
            return Err(damaged());
        }
        let mut file = json!({"creatorId":scope.creator,"fileId":file_id,"originalFilename":self.name,
           "mimeType":self.mime,"sourceKind":source_kind(self.mime),"sizeBytes":self.size,
           "storageKey":format!("{prefix}{file_id}/source"),"uploadState":"pending","downloadable":false,
           "premium":false,"restricted":false,"revision":1,"createdAt":now,"updatedAt":now});
        if let Some(sha) = self.checksum {
            file["checksumSha256"] = json!(sha)
        }
        if let Some(work) = self.work {
            file["metadata"] = json!({"publishingWorkId":work})
        }
        Ok(file)
    }
    /// Call with the authorized storage prefix and a trusted host-selected ID.
    pub fn prepare(
        &self,
        scope: Scope<'_>,
        work: Option<&Value>,
        file_id: &str,
        prefix: &str,
        now: &str,
    ) -> Result<Value> {
        self.validate_work(scope, work)?;
        if file_id.is_empty()
            || matches!(file_id, "." | "..")
            || file_id.contains(['/', '\\', '%', '?', '#'])
            || file_id.chars().any(char::is_control)
        {
            return Err(invalid("Invalid file ID."));
        }
        self.pending(scope, file_id, prefix, now)
    }
}

impl<'a> Stage<'a> {
    pub fn parse(id: &'a str, body: &'a Value) -> Result<Self> {
        let mut identity = json!({"action":"stage-upload","id":id});
        if let Some(rev) = body.get("expectedRevision") {
            identity["expectedRevision"] = rev.clone()
        }
        if let Some(upload) = body.get("upload") {
            identity["input"] = upload.clone()
        }
        Ok(Self {
            edit: Edit::parse(id, body, identity)?,
            upload: &body["upload"],
        })
    }
    pub fn operation_id(&self) -> &str {
        self.edit.operation
    }
    pub fn workflow_id(&self) -> &str {
        self.edit.id
    }
    pub fn file_id(&self) -> String {
        fingerprint(&json!([self.edit.id, self.edit.operation, "source"]))[..40].to_owned()
    }
    pub fn object_id(&self) -> String {
        fingerprint(&json!([self.edit.id, self.edit.operation]))[..40].to_owned()
    }

    /// Recheck any referenced Work before issuing a grant, even on replay.
    pub fn upload(
        &self,
        scope: Scope<'_>,
        draft: Option<&Value>,
        receipt: Option<&Value>,
        max_bytes: u64,
    ) -> Outcome<Upload<'a>> {
        if let Some(receipt) = receipt {
            if receipt["digest"] != self.edit.digest {
                return Err(
                    conflict("This operation identity was used with different content.").into(),
                );
            }
        } else {
            self.edit.editable(scope, draft)?;
        }
        Upload::parse(self.upload, max_bytes)
    }

    fn item(&self, row: &Value, file: &Value) -> Value {
        let preview = row["entry"]["intent"] == "preview";
        let targets = if preview && row["entry"]["target"].is_object() {
            json!([row["entry"]["target"]["id"]])
        } else {
            json!([])
        };
        json!({"id":self.object_id(),"operationId":self.edit.operation,"sourceFileId":self.file_id(),
           "filename":file["originalFilename"],"media":media(file),"role":if preview{"preview"}else{"original"},
           "state":"pending","targets":targets,"provenance":if preview{"uploaded_prepared"}else{"uploaded_original"}})
    }

    /// The accepted response has the original {draft, file, objectId}
    /// shape. Persist its file with insert-only semantics and an upload
    /// audit in the same transaction as the update. A replay has no update.
    pub fn plan(&self, scope: Scope<'_>, state: Intake<'_>) -> Outcome<Plan> {
        let upload = self.upload(scope, state.draft, state.receipt, state.max_bytes)?;
        let file_id = self.file_id();
        if let Some(receipt) = state.receipt {
            let stored = &receipt["result"];
            let row = &stored["draft"];
            let prior = &stored["file"];
            let created = prior["createdAt"].as_str().ok_or_else(damaged)?;
            let file = upload.prepare(
                scope,
                state.publishing_work,
                &file_id,
                state.prefix,
                created,
            )?;
            if prior != &file || stored["objectId"] != self.object_id() {
                return Err(damaged().into());
            }
            let checked = self.edit.replay_result(scope, receipt, row, |r| {
                r["state"] == "draft"
                    && objects(r).ok().and_then(|items| items.last()) == Some(&self.item(r, &file))
            })?;
            if state.current_file != Some(&file) {
                return Err(stale_file().into());
            }
            return Ok(Plan {
                response: json!({"draft":checked.response,"file":file,"objectId":self.object_id()}),
                update: None,
            });
        }
        if state.current_file.is_some() {
            return Err(stale_file().into());
        }
        let rev = self.edit.editable(scope, state.draft)?;
        let mut row = state.draft.ok_or_else(missing)?.clone();
        let file = upload.prepare(
            scope,
            state.publishing_work,
            &file_id,
            state.prefix,
            state.now,
        )?;
        let item = self.item(&row, &file);
        if !present(&row["title"]) {
            row["title"] = json!(blocks::prefix(without_extension(upload.name), 300)?)
        }
        push(&mut row, item)?;
        let mut plan = self.edit.save(row, state.now, rev)?;
        plan.response = json!({"draft":plan.response,"file":file,"objectId":self.object_id()});
        let stored = &mut plan.update.as_mut().ok_or_else(damaged)?.receipt["result"];
        *stored = json!({"draft":stored.take(),"file":file,"objectId":self.object_id()});
        Ok(plan)
    }
}
