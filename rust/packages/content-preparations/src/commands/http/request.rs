//! Route selection and JSON request parsing for the private Studio editor.
//! Callers authenticate via their verified session adapter before decoding.
//! No user ID, membership assertion, credential or home comes from a body.
use super::{Error, Result, Value, error, invalid, json};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    List,
    ReviewMedia,
    AnnouncementDraft,
    AnnouncementReview,
    ReleaseStatus,
    CancelRelease,
    ResumeRelease,
    Export,
    Restore,
    Get,
    Contents,
    Collections,
    Standalone,
    Intake,
    Capabilities,
    Presets,
    Versions,
    Begin,
    Revise,
    Add,
    Stage,
    Complete,
    Review,
    AcceptRelease,
    Previews,
    Save,
    Resume,
    Refresh,
    Cancel,
    Capture,
    Change,
    Apply,
    ApplyReviewed,
    ApplyChanges,
}

#[derive(Clone, Copy)]
pub struct Matched<'a> {
    route: Route,
    raw_id: Option<&'a str>,
    raw_object: Option<&'a str>,
    raw_media: Option<(&'a str, &'a str)>,
    read: bool,
    head: bool,
}

/// Pass the URL pathname without its query. Decode placeholders once,
/// after authentication. Leave unrelated methods and routes to their owner.
pub fn select<'a>(method: &str, path: &'a str) -> Option<Matched<'a>> {
    let normalized = path
        .strip_prefix("/api")
        .filter(|p| p.starts_with("/studio/content"))
        .unwrap_or(path);
    let core = normalized.strip_prefix('/')?;
    let parts = core
        .strip_suffix('/')
        .unwrap_or(core)
        .split('/')
        .collect::<Vec<_>>();
    if !(3..=9).contains(&parts.len())
        || parts.iter().any(|s| s.is_empty())
        || !parts[0].eq_ignore_ascii_case("studio")
        || !parts[1].eq_ignore_ascii_case("content")
    {
        return None;
    }
    let head = method.eq_ignore_ascii_case("HEAD");
    let verb = if head {
        "GET".to_owned()
    } else {
        method.to_ascii_uppercase()
    };
    let read = verb == "GET";
    let target = parts[2].to_ascii_lowercase();
    let tail = parts.get(4).map(|s| s.to_ascii_lowercase());
    let route = match (verb.as_str(), target.as_str(), parts.len(), tail.as_deref()) {
        ("GET", "releases", 4, _) => Route::ReleaseStatus,
        ("POST", "releases", 5, Some("cancel")) => Route::CancelRelease,
        ("POST", "releases", 5, Some("resume")) => Route::ResumeRelease,
        ("GET", "export", 3, _) => Route::Export,
        ("POST", "restore", 3, _) => Route::Restore,
        ("GET", "workflows", 3, _) => Route::List,
        ("GET", "workflows", 4, _) => Route::Get,
        ("GET", "workflows", 9, Some("reviews")) if parts[6].eq_ignore_ascii_case("images") => {
            Route::ReviewMedia
        }
        ("GET", "workflows", 5, Some("contents")) => Route::Contents,
        ("GET", "intake-capabilities", 3, _) => Route::Intake,
        ("GET", "capabilities", 3, _) => Route::Capabilities,
        ("GET", "collections", 3, _) => Route::Collections,
        ("GET", "standalone-images", 3, _) => Route::Standalone,
        ("GET", "presets", 3, _) => Route::Presets,
        ("GET", "presets", 5, Some("versions")) => Route::Versions,
        ("POST", "workflows", 3, _) => Route::Begin,
        ("PATCH", "workflows", 4, _) => Route::Revise,
        ("PATCH", "presets", 4, _) => Route::Change,
        ("POST", "workflows", 5, Some("objects")) => Route::Add,
        ("POST", "workflows", 5, Some("uploads")) => Route::Stage,
        ("POST", "workflows", 7, Some("objects")) if parts[6].eq_ignore_ascii_case("complete") => {
            Route::Complete
        }
        ("POST", "workflows", 5, Some("previews")) => Route::Previews,
        ("POST", "workflows", 5, Some("announcement-draft")) => Route::AnnouncementDraft,
        ("POST", "workflows", 6, Some("announcement-draft"))
            if parts[5].eq_ignore_ascii_case("review") =>
        {
            Route::AnnouncementReview
        }
        ("POST", "workflows", 5, Some("review")) => Route::Review,
        ("POST", "workflows", 5, Some("release")) => Route::AcceptRelease,
        ("POST", "workflows", 5, Some("save")) => Route::Save,
        ("POST", "workflows", 5, Some("resume")) => Route::Resume,
        ("POST", "workflows", 5, Some("refresh-references")) => Route::Refresh,
        ("POST", "workflows", 5, Some("cancel")) => Route::Cancel,
        ("POST", "workflows", 5, Some("preset")) => Route::Capture,
        ("POST", "workflows", 5, Some("apply-changes")) => Route::ApplyChanges,
        ("POST", "workflows", 5, Some("apply-preset")) => Route::Apply,
        ("POST", "workflows", 5, Some("apply-reviewed-preset")) => Route::ApplyReviewed,
        _ => return None,
    };
    Some(Matched {
        route,
        raw_id: parts.get(3).copied(),
        raw_object: parts.get(5).copied(),
        raw_media: parts.get(7).copied().zip(parts.get(8).copied()),
        read,
        head,
    })
}

fn decode(value: &str) -> Result<String> {
    let bad = || invalid("Choose a valid preparation resource.");
    let mut out = vec![];
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
        } else {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|v| char::from(v).to_digit(16))
                    .ok_or_else(bad)
            };
            out.push((16 * digit()? + digit()?) as u8);
        }
    }
    String::from_utf8(out).map_err(|_| bad())
}

#[derive(Clone, Copy)]
pub enum Session<'a> {
    /// Trusted, unexpired, non-customer subject. Verify the session and roles
    /// in the host before constructing this variant.
    Creator(&'a str),
    Customer,
    Invalid,
}

pub struct Request {
    pub(super) route: Route,
    pub(super) actor: String,
    pub(super) creator: String,
    pub(super) id: String,
    pub(super) object_id: String,
    pub(super) media: Option<(String, String)>,
    pub(super) head: bool,
    pub(super) body: Value,
    pub(super) read: bool,
}

impl Request {
    pub fn actor(&self) -> &str {
        &self.actor
    }
    pub fn creator(&self) -> &str {
        &self.creator
    }
    pub fn route(&self) -> Route {
        self.route
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn object_id(&self) -> &str {
        &self.object_id
    }
    pub fn body(&self) -> &Value {
        &self.body
    }
}

impl Matched<'_> {
    pub fn is_head(&self) -> bool {
        self.head
    }
    pub fn reads_body(&self) -> bool {
        !self.read
    }
    /// The host bounds and decodes transport bytes first. Supply a query
    /// Creator only when there was exactly one such parameter. A Creator
    /// identifies the requested resource; it does not prove access.
    pub fn parse(
        self,
        session: Session<'_>,
        query_creator: Option<&str>,
        bytes: &[u8],
        limit: usize,
    ) -> Result<Request> {
        let actor = match session {
            Session::Creator(actor) if !actor.is_empty() => actor,
            Session::Customer => {
                return Err(error(
                    403,
                    "creator_access_denied",
                    "Customer accounts do not have creator access.",
                ));
            }
            _ => {
                return Err(error(
                    401,
                    "authentication_invalid",
                    "A verified, unexpired creator session is required.",
                ));
            }
        };
        let id = self.raw_id.map(decode).transpose()?.unwrap_or_default();
        let object_id = self.raw_object.map(decode).transpose()?.unwrap_or_default();
        if !(1..=128 * 1024 * 1024).contains(&limit) {
            return Err(Error::Unavailable.into());
        }
        let body = if self.read || bytes.is_empty() {
            json!({})
        } else {
            if bytes.len() > limit {
                return Err(error(
                    413,
                    "invalid_input",
                    "This preparation request is too large.",
                ));
            }
            serde_json::from_slice::<Value>(bytes)
                .ok()
                .filter(|v| v.is_object())
                .ok_or_else(|| invalid("A JSON object is required."))?
        };
        let creator = query_creator
            .or_else(|| body["creatorId"].as_str())
            .unwrap_or_default()
            .to_owned();
        Ok(Request {
            route: self.route,
            actor: actor.to_owned(),
            id,
            object_id,
            media: self
                .raw_media
                .map(|(output, component)| -> Result<_> {
                    Ok((decode(output)?, decode(component)?))
                })
                .transpose()?,
            head: self.head,
            creator,
            body,
            read: self.read,
        })
    }
}

/// A host can serialize this only after committing the guarded read/write
/// set and finishing any post-commit action. Always suppress a HEAD body.
#[derive(Debug, Serialize)]
pub struct Reply {
    pub status: u16,
    pub headers: Value,
    pub body: Option<Value>,
}

impl Matched<'_> {
    pub fn reply(&self, result: Result<Value>) -> Reply {
        let (status, body) = match result {
            Ok(v) => (200, v),
            Err(e) if self.route == Route::ReviewMedia && e.code == "review_unavailable" => {
                (e.status, json!({"message":e.message}))
            }
            Err(e) => (e.status, json!({"code":e.code,"message":e.message})),
        };
        let headers = json!({"content-type":"application/json; charset=utf-8","cache-control":"private, no-store"});
        Reply {
            status,
            headers,
            body: (!self.head).then_some(body),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_have_single_decoding_and_narrow_ownership() {
        assert!(select("POST", "/api/studio/content/export").is_none());
        assert!(select("GET", "/api/studio/content/restore").is_none());
        let acceptance = select("POST", "/studio/content/workflows/work/release").unwrap();
        assert_eq!(acceptance.route, Route::AcceptRelease);
        assert!(select("GET", "/studio/content/workflows/work/release").is_none());
        assert!(select("POST", "/studio/content/workflows/work/release/extra").is_none());
        assert!(
            select(
                "POST",
                "/studio/content/workflows/work/objects/id/complete//"
            )
            .is_none()
        );
        let route = select(
            "POST",
            "/api/studio/content/Workflows/%252F/objects/A%20B/complete/",
        )
        .unwrap();
        let input = route
            .parse(
                Session::Creator("reader"),
                Some("selected"),
                br#"{"creatorId":"ignored","actorId":"ignored"}"#,
                1024,
            )
            .unwrap();
        assert_eq!(input.id(), "%2F");
        assert_eq!(input.object_id(), "A B");
        assert_eq!(input.actor(), "reader");
        assert_eq!(input.creator(), "selected");
        assert_eq!(input.route(), Route::Complete);
    }

    #[test]
    fn validate_identity_before_touching_path_or_body() {
        let route = select("PATCH", "/studio/content/workflows/%ba").unwrap();
        for (actor, code) in [
            (Session::Customer, 403),
            (Session::Invalid, 401),
            (Session::Creator(""), 401),
            (Session::Creator("reader"), 400),
        ] {
            let Err(e) = route.parse(actor, None, b"bad", 1) else {
                panic!("invalid request")
            };
            assert_eq!(e.status, code);
            assert_eq!(
                route.reply(Err(e)).headers["cache-control"],
                "private, no-store"
            );
        }
        let head = select("HEAD", "/studio/content/workflows").unwrap();
        assert!(
            head.parse(Session::Creator("reader"), None, b"bad", 1)
                .is_ok()
        );
        assert!(head.reply(Err(invalid("no"))).body.is_none());
    }
}
