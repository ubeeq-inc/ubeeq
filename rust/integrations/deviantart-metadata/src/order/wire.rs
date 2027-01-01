//! Fixed API requests for the reviewed order protocol. No credential,
//! redirect, retry or HTTP client lives here. The host must authenticate
//! the selected account, persist the attempt and disable transport retries.
use super::{Attempt, Checkpoint, Error, Kind, Next, Result, problem};
use serde_json::Value;
use std::collections::BTreeSet;
use url::{Url, form_urlencoded};

const ROOT: &str = "https://www.deviantart.com/api/v1/oauth2/gallery/";
const LIMIT: usize = 24;
const INVALID: Error = problem(
    Kind::InvalidResponse,
    "DeviantArt returned an incomplete gallery page.",
);
const INPUT: Error = problem(Kind::PreflightBlocked, "Invalid gallery order request.");
const UNKNOWN: Error = problem(
    Kind::ReconciliationRequired,
    "Verify the gallery before considering another move.",
);

fn identifier(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}

fn offset(value: &str) -> Result<usize> {
    let n = value.parse::<usize>().map_err(|_| INVALID)?;
    if n >= 50_000 || value != n.to_string() {
        return Err(INVALID);
    }
    Ok(n)
}

fn valid_reply(status: u16, body: &Value) -> bool {
    status == 200
        && body.is_object()
        && ["error", "error_code", "error_description", "errors"]
            .iter()
            .all(|k| body[*k].is_null())
        && body.get("success").is_none_or(|v| v == true)
        && body.get("status").is_none_or(|v| v == "success")
}

fn member(row: &Value) -> Result<String> {
    let value = ["deviationid", "uuid", "id"]
        .into_iter()
        .find_map(|k| row.get(k))
        .and_then(Value::as_str)
        .filter(|id| identifier(id))
        .ok_or(INVALID)?;
    if row
        .get("uuid")
        .is_some_and(|uuid| !uuid.as_str().is_some_and(|v| v.eq_ignore_ascii_case(value)))
    {
        return Err(INVALID);
    }
    Ok(value.to_owned())
}

/// A fresh GET for one specific checkpoint and observed account.
/// Send with Cache-Control: no-cache and do not follow redirects.
pub struct PageRequest {
    checkpoint: Checkpoint,
    url: Url,
    offset: usize,
}

impl PageRequest {
    /// Pass a new cache discriminator per read, including after a process restart.
    pub fn new(checkpoint: Checkpoint, gallery: &str, username: &str, nonce: u64) -> Result<Self> {
        let Next::Read { cursor } = checkpoint.next_action()? else {
            return Err(INPUT);
        };
        if !identifier(gallery) || !identifier(username) {
            return Err(INPUT);
        }
        let offset = offset(cursor.as_deref().unwrap_or("0"))?;
        if offset != checkpoint.expected_offset()? {
            return Err(UNKNOWN);
        }
        let mut url = Url::parse(ROOT).map_err(|_| INPUT)?;
        url.path_segments_mut()
            .map_err(|_| INPUT)?
            .pop_if_empty()
            .push(gallery);
        url.query_pairs_mut().extend_pairs([
            ("username", username),
            ("mature_content", "true"),
            ("offset", &offset.to_string()),
            ("limit", &LIMIT.to_string()),
            ("with_session", "true"),
            ("_", &nonce.to_string()),
        ]);
        Ok(Self {
            checkpoint,
            url,
            offset,
        })
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    /// Supply the bounded JSON response to this GET. Never omit a malformed
    /// entry or skip a gap, since every member occupies a position.
    pub fn observe(self, status: u16, body: &Value) -> Result<Checkpoint> {
        if !valid_reply(status, body) {
            return Err(INVALID);
        }
        let mut sources = ["results", "deviations", "items"]
            .into_iter()
            .filter_map(|k| body.get(k));
        let rows = sources
            .next()
            .and_then(Value::as_array)
            .filter(|r| r.len() <= LIMIT && sources.next().is_none())
            .ok_or(INVALID)?;
        let mut seen = BTreeSet::new();
        let items = rows.iter().map(member).collect::<Result<Vec<_>>>()?;
        if items.iter().any(|v| !seen.insert(v.to_ascii_lowercase())) {
            return Err(INVALID);
        }
        let next = match &body["has_more"] {
            v if v == true || v == 1 || v == "true" || v == "1" => {
                let v = &body["next_offset"];
                let cursor = match v.as_u64() {
                    Some(n) => n.to_string(),
                    None => v.as_str().ok_or(INVALID)?.to_owned(),
                };
                if items.is_empty() || offset(&cursor)? != self.offset + items.len() {
                    return Err(INVALID);
                }
                Some(cursor)
            }
            v if v == false || v == 0 || v == "false" || v == "0" => None,
            Value::Null
                if body.get("has_more").is_none()
                    && body["next_offset"].is_null()
                    && rows.len() < LIMIT =>
            {
                None
            }
            _ => return Err(INVALID),
        };
        self.checkpoint.page(&items, next)
    }
}

/// A single POST. The host stores `checkpoint()` under the live lease
/// before sending `form()` once as application/x-www-form-urlencoded.
pub struct MoveRequest {
    attempt: Attempt,
    form: String,
}

impl MoveRequest {
    pub fn new(attempt: Attempt, gallery: &str) -> Result<Self> {
        let (deviation, position) = attempt.movement()?;
        if !identifier(gallery) || !identifier(deviation) {
            return Err(INPUT);
        }
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("folderid", gallery)
            .append_pair("deviationid", deviation)
            .append_pair("position", &position.to_string())
            .finish();
        Ok(Self { attempt, form })
    }

    pub fn url(&self) -> &'static str {
        "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update_deviation_order"
    }
    pub fn form(&self) -> &str {
        &self.form
    }
    pub fn checkpoint(&self) -> &Attempt {
        &self.attempt
    }

    /// Only explicit acceptance can advance the position model. A missing,
    /// malformed or contradictory reply leaves the persisted attempt unsafe.
    pub fn confirm(self, status: u16, body: &Value) -> Result<Checkpoint> {
        if !valid_reply(status, body) || (body["success"] != true && body["status"] != "success") {
            return Err(UNKNOWN);
        }
        self.attempt.accepted()
    }
}
