//! Read one component of the current private release review. A path selects
//! an entry in a stored manifest. It never supplies a file key, URL, actor,
//! filename, MIME type or authority for a storage operation.
use super::{
    Failure, Record, Result, Value, error, get_current, http::Studio, identifier, json, objects,
    release, representations, scoped,
};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The host must check current custody, safety and scope for this exact
/// selection. Keep this material internal even when a read fails.
pub enum Source {
    Representation {
        work: Value,
        component: Value,
    },
    Connected {
        command: Value,
        component_id: String,
    },
    AnnouncementFile {
        media_key: String,
        filename: Option<String>,
    },
    AnnouncementImage {
        media_key: String,
    },
    Staged {
        file: Value,
    },
}

#[must_use]
pub struct Read {
    source: Source,
    expires: OffsetDateTime,
    head: bool,
}

pub struct File {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub filename: Option<String>,
}

pub struct Reply {
    pub headers: Value,
    pub body: Option<Vec<u8>>,
}

/// Do not expose the storage location or distinguish an unauthorized
/// file from a missing one.
pub fn unavailable() -> Failure {
    error(
        404,
        "review_unavailable",
        "The reviewed image is unavailable. Prepare a fresh review.",
    )
}
pub fn connected_missing() -> Failure {
    error(
        404,
        "not_found",
        "The reviewed connected image is unavailable.",
    )
}
fn stale() -> Failure {
    error(
        404,
        "review_stale",
        "Prepare the current exact release to inspect this media.",
    )
}
fn time(value: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339).map_err(|_| stale())
}
fn unique<T>(mut rows: impl Iterator<Item = T>) -> Result<Option<T>> {
    let first = rows.next();
    if rows.next().is_some() {
        return Err(unavailable());
    }
    Ok(first)
}
fn named<'a>(values: &'a Value, key: &str, id: &str) -> Result<Option<&'a Value>> {
    unique(
        values
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v[key] == id),
    )
}
fn private_text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|v| !v.is_empty() && !v.chars().any(char::is_control))
        .ok_or_else(unavailable)
}
fn in_home(view: &impl Studio, value: &Value) -> bool {
    let scope = view.scope();
    value.get("tenantId").is_none_or(|v| v == scope.tenant)
        && value.get("cellId").is_none_or(|v| v == scope.cell)
        && value.get("creatorId").is_none_or(|v| v == scope.creator)
}

pub(super) fn select(
    view: &impl Studio,
    draft_id: &str,
    review_id: &str,
    output: &str,
    component: &str,
    head: bool,
    at: &str,
) -> Result<Read> {
    let mut draft = get_current(view, draft_id)?;
    let review = &draft["review"];
    let release = release::read(view, review_id)?.ok_or_else(stale)?;
    let expires = time(review["expiresAt"].as_str().ok_or_else(stale)?)?;
    if !in_home(view, &draft)
        || !in_home(view, review)
        || review["id"] != review_id
        || release["draftId"] != draft_id
        || release["reviewId"] != review_id
        || !draft["revision"].is_u64()
        || review["workflowRevision"] != draft["revision"]
        || release["revision"] != draft["revision"]
        || review["fingerprint"]
            .as_str()
            .is_none_or(|digest| digest.len() != 64)
        || release["fingerprint"] != review["fingerprint"]
        || expires <= time(at)?
    {
        return Err(stale());
    }
    // Acceptance legitimately changes the state and adds an operation.
    // Before acceptance the entire reviewed draft must still match.
    if release["state"] == "prepared" {
        draft.as_object_mut().ok_or_else(stale)?.remove("review");
        if draft["state"] != "draft" || release["fingerprint"] != super::fingerprint(&draft) {
            return Err(stale());
        }
    }
    if [output, component]
        .iter()
        .any(|v| v.is_empty() || v.chars().any(char::is_control))
    {
        return Err(unavailable());
    }
    let source = if let Some(id) = output.strip_prefix("connected-") {
        let command = named(&release["connected"], "id", id)?
            .filter(|row| !id.is_empty() && in_home(view, row))
            .ok_or_else(connected_missing)?;
        Source::Connected {
            command: command.clone(),
            component_id: component.to_owned(),
        }
    } else if output.starts_with("announcement-") {
        announcement(view, &release, output, component)?
    } else {
        native(view, &release, output, component)?
    };
    Ok(Read {
        source,
        expires,
        head,
    })
}

// A targeted release stores the same immutable file once for each
// destination document using it. Only coalesce these entries when the
// reviewed destinations account for every copy. A single staged entry
// remains compatible with historical drafts that shared the file list.
fn staged_image<'a>(release: &'a Value, key: &str) -> Result<Option<&'a Value>> {
    let mut files = release["announcementMediaFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| file["mediaKey"] == key);
    let Some(first) = files.next() else {
        return Ok(None);
    };
    let mut copies = 1;
    for file in files {
        if file != first {
            return Err(unavailable());
        }
        copies += 1;
    }
    if copies == 1 {
        return Ok(Some(first));
    }
    let trigger = &release["announcementTrigger"];
    let mut uses = 0;
    for (step, documents) in release["announcementMedia"]
        .as_object()
        .ok_or_else(unavailable)?
    {
        let selected = match step.as_str() {
            "initial" => trigger,
            "follow_up" => &trigger["followUp"],
            _ => return Err(unavailable()),
        };
        for (destination, blocks) in documents.as_object().ok_or_else(unavailable)? {
            if !blocks
                .as_array()
                .ok_or_else(unavailable)?
                .iter()
                .any(|block| block["type"] == "image" && block["mediaKey"] == key)
            {
                continue;
            }
            let bindings = selected["destinations"]
                .as_array()
                .ok_or_else(unavailable)?;
            unique(
                bindings
                    .iter()
                    .filter(|b| b["settings"]["destinationId"] == *destination),
            )?
            .ok_or_else(unavailable)?;
            uses += 1;
        }
    }
    if uses != copies {
        return Err(unavailable());
    }
    Ok(Some(first))
}

fn announcement(
    view: &impl Studio,
    release: &Value,
    output: &str,
    component: &str,
) -> Result<Source> {
    let missing = || {
        error(
            404,
            "not_found",
            "The reviewed announcement image is unavailable.",
        )
    };
    if release
        .get("announcementMediaFiles")
        .is_some_and(|v| !v.is_array())
    {
        return Err(unavailable());
    }
    let steps = release["announcementMedia"]
        .as_object()
        .ok_or_else(missing)?;
    let groups = steps.iter().flat_map(|(step, documents)| {
        documents
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(move |(destination, blocks)| {
                (format!("announcement-{step}-{destination}") == output).then_some(blocks)
            })
    });
    let block = named(unique(groups)?.ok_or_else(missing)?, "id", component)?
        .filter(|b| in_home(view, b))
        .ok_or_else(missing)?;
    let key = private_text(&block["mediaKey"]).map_err(|_| missing())?;
    match block["type"].as_str() {
        Some("file") => Ok(Source::AnnouncementFile {
            media_key: key.to_owned(),
            filename: block["filename"].as_str().map(str::to_owned),
        }),
        Some("image") => match staged_image(release, key)? {
            Some(file) => {
                if !in_home(view, file) {
                    return Err(unavailable());
                }
                private_text(&file["privateKey"])?;
                Ok(Source::Staged { file: file.clone() })
            }
            None => Ok(Source::AnnouncementImage {
                media_key: key.to_owned(),
            }),
        },
        _ => Err(missing()),
    }
}

fn native(view: &impl Studio, release: &Value, output: &str, component_id: &str) -> Result<Source> {
    let missing = || error(404, "not_found", "The reviewed image is unavailable.");
    let manifest = named(&release["outputs"], "id", output)?.ok_or_else(missing)?;
    let row = named(&manifest["assets"], "id", component_id)?
        .filter(|r| matches!(r["kind"].as_str(), Some("image" | "document")))
        .ok_or_else(missing)?;
    representations::reviewed_file(manifest, output, &row["file"]).map_err(|_| unavailable())?;
    let subject = &manifest["subject"];
    if subject["kind"] != "work"
        || [manifest, subject, row, &row["file"]]
            .iter()
            .any(|v| !in_home(view, v))
    {
        return Err(unavailable());
    }
    let work_id = private_text(&subject["id"])?;
    let work = view
        .read(Record::Work, work_id)
        .map_err(|_| unavailable())?
        .filter(|w| representations::active(view, w, work_id))
        .ok_or_else(unavailable)?;
    if row["sourceAssetId"].is_null() && row["sourceFileId"].is_null() {
        return Err(unavailable());
    }
    let digest = private_text(&row["sourceChecksum"])?;
    if !row["sourceAssetId"].is_null() {
        let id = private_text(&row["sourceAssetId"])?;
        let asset = view
            .asset(id)
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        if !scoped(view, &asset)
            || !in_home(view, &asset)
            || asset["assetId"] != id
            || !asset["deletedAt"].is_null()
            || !asset["replacedByAssetId"].is_null()
            || asset["status"] != "ready"
            || asset["checksumSha256"] != digest
            || asset["metadata"]["sourceFileId"] != row["sourceFileId"]
        {
            return Err(unavailable());
        }
    }
    if !row["sourceFileId"].is_null() {
        let id = identifier(private_text(&row["sourceFileId"])?).map_err(|_| unavailable())?;
        let file = view
            .read(Record::SourceFile, id)
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        if !objects::file_ok(view, id, &file)
            || !in_home(view, &file)
            || file["uploadState"] != "ready"
            || !file["deletedAt"].is_null()
            || !file["checksumSha256"].is_null() && file["checksumSha256"] != digest
        {
            return Err(unavailable());
        }
    }
    Ok(Source::Representation {
        work,
        component: row.clone(),
    })
}

fn check_file(file: &File, descriptor: &Value, mime: &str, checksum: &str) -> Result<()> {
    use std::fmt::Write;
    let mut digest = String::with_capacity(64);
    for b in Sha256::digest(&file.bytes) {
        write!(digest, "{b:02x}").map_err(|_| unavailable())?;
    }
    if descriptor[mime] != file.mime_type
        || descriptor["sizeBytes"].as_u64() != Some(file.bytes.len() as u64)
        || descriptor[checksum] != digest
    {
        return Err(unavailable());
    }
    Ok(())
}

fn attachment(input: Option<&str>) -> Result<String> {
    let name = input
        .unwrap_or("reviewed-attachment")
        .rsplit(['/', '\\'])
        .next()
        .ok_or_else(unavailable)?;
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 1024
        || name.chars().any(char::is_control)
    {
        return Err(unavailable());
    }
    let ascii = name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect::<String>();
    let quoted = ascii.replace('\\', "\\\\").replace('"', "\\\"");
    let mut value = format!("attachment; filename=\"{quoted}\"");
    if !name.is_ascii()
        || name
            .as_bytes()
            .windows(3)
            .any(|s| s[0] == b'%' && s[1].is_ascii_hexdigit() && s[2].is_ascii_hexdigit())
    {
        use std::fmt::Write;
        value.push_str("; filename*=UTF-8''");
        for b in name.bytes() {
            if b.is_ascii_alphanumeric() || b"!#$&+-.^_|~".contains(&b) {
                value.push(char::from(b));
            } else {
                write!(value, "%{b:02X}").map_err(|_| unavailable())?;
            }
        }
    }
    Ok(value)
}

impl Read {
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Call with a current clock *after* bounded I/O, verified host policy
    /// and a successful conditional read of the complete authority set.
    /// A HEAD request still verifies the selected bytes and their length.
    pub fn finish(self, file: File, at: &str, maximum: usize) -> Result<Reply> {
        if self.expires <= time(at)? {
            return Err(stale());
        }
        let size = file.bytes.len();
        if size == 0 || size > maximum.min(128 * 1024 * 1024) {
            return Err(unavailable());
        }
        let mime = file.mime_type.as_str();
        let Some((top, sub)) = mime.split_once('/') else {
            return Err(unavailable());
        };
        if mime.len() > 255
            || [top, sub].iter().any(|v| {
                v.is_empty()
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-.+_".contains(&b))
            })
        {
            return Err(unavailable());
        }
        let raster = matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif"
        );
        if top.eq_ignore_ascii_case("image") && !raster {
            return Err(unavailable());
        }
        let mut filename = file.filename.as_deref();
        match &self.source {
            Source::Representation { component, .. } => {
                let descriptor = &component["file"];
                check_file(&file, descriptor, "mimeType", "checksumSha256")?;
                filename = descriptor["filename"].as_str();
            }
            Source::AnnouncementFile {
                filename: reviewed, ..
            } => {
                filename = reviewed.as_deref().or(filename);
            }
            Source::Staged { file: descriptor } => {
                check_file(&file, descriptor, "mime", "checksum")?;
                if !raster {
                    return Err(unavailable());
                }
            }
            Source::AnnouncementImage { .. } => {
                if !raster || mime == "image/avif" || size > 10 * 1024 * 1024 {
                    return Err(unavailable());
                }
            }
            Source::Connected { .. } => {
                if !raster {
                    return Err(unavailable());
                }
            }
        }
        let mut headers = json!({"cache-control":"private, no-store","x-content-type-options":"nosniff",
            "content-type":mime, "content-length":size.to_string()});
        if !raster {
            headers["content-disposition"] = json!(attachment(filename)?);
        }
        Ok(Reply {
            headers,
            body: (!self.head).then_some(file.bytes),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bounded_attachment_names_reach_the_headers() {
        assert_eq!(
            attachment(None).unwrap(),
            "attachment; filename=\"reviewed-attachment\""
        );
        assert_eq!(
            attachment(Some("../folder\\a\"b.pdf")).unwrap(),
            "attachment; filename=\"a\\\"b.pdf\""
        );
        assert_eq!(
            attachment(Some("雪 a.pdf")).unwrap(),
            "attachment; filename=\"? a.pdf\"; filename*=UTF-8''%E9%9B%AA%20a.pdf"
        );
        for invalid in ["", "..", "x\nHeader", "x\r", "\0", "a/.."] {
            assert_eq!(attachment(Some(invalid)), Err(unavailable()));
        }
    }
}
