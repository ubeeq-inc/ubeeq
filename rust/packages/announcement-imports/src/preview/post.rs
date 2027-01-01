//! An incoming post can include short-lived retrieval addresses. Drop those
//! at construction. Only a checked post in a finished scan can be exported.
use super::{Invalid, Request, snapshot};
use crate::{Candidate, Exclusion, LocalTime, Scope, valid_text};
use serde::Deserialize;
use serde_json::{Value, json};
use ubeeq_ecmascript_date::parse;

#[derive(Deserialize)]
#[serde(try_from = "Value")]
pub struct Post(Value);
impl TryFrom<Value> for Post {
    type Error = Invalid;
    fn try_from(mut v: Value) -> Result<Self, Invalid> {
        v.as_object_mut().ok_or(Invalid::Post)?.remove("retrieval");
        if !snapshot::only(
            &v,
            "remoteId sourceUrl attribution postedAt remoteEditedAt snapshot visibility completeness reasons providerCursor",
        ) {
            return Err(Invalid::Post);
        }
        Ok(Self(v))
    }
}

pub struct Observation {
    pub key: String,
    pub remote: Value,
    pub reason: Option<Exclusion>,
    pub provenance_only: bool,
}
fn date(v: &Value, local: &impl LocalTime) -> Result<Option<i64>, Invalid> {
    if v.is_null() {
        return Ok(None);
    }
    parse(v.as_str().ok_or(Invalid::Post)?, local)
        .map(|n| Some(n as i64))
        .ok_or(Invalid::Post)
}
fn identity(v: &Value) -> Result<&str, Invalid> {
    v.as_str()
        .filter(|s| valid_text(s, 1000))
        .ok_or(Invalid::Post)
}
pub(super) struct Details {
    pub observation: Observation,
    pub selected: bool,
    pub before_window: bool,
}
impl Post {
    pub(super) fn check(
        mut self,
        req: &Request,
        scope: &Scope<'_>,
        local: &impl LocalTime,
    ) -> Result<Details, Invalid> {
        let v = &mut self.0;
        let provider = req.discovery().provider;
        if !snapshot::optional_url(v, "sourceUrl")
            || v.get("postedAt").is_none()
            || v.get("remoteEditedAt").is_none()
            || !matches!(
                v["visibility"].as_str(),
                Some("public" | "restricted" | "unknown")
            )
            || !matches!(
                v["completeness"].as_str(),
                Some("full" | "partial" | "metadata_only" | "unavailable")
            )
            || v.get("providerCursor")
                .is_some_and(|s| !snapshot::text(s, 8192))
            || !snapshot::list(&v["reasons"], 100)
                .is_some_and(|items| items.iter().all(|s| snapshot::text(s, 1000)))
        {
            return Err(Invalid::Post);
        }
        let posted = date(&v["postedAt"], local)?;
        date(&v["remoteEditedAt"], local)?;
        if posted.is_none() && scope.original()["includeMetadataOnly"] == true {
            v["snapshot"] = json!({"blocks":[],"attachments":[],"layout":[],"links":[],"tags":[]});
            v["completeness"] = json!("metadata_only");
            let reasons = v["reasons"].as_array_mut().ok_or(Invalid::Post)?;
            if reasons.len() >= 100 {
                return Err(Invalid::Post);
            }
            reasons.push(json!("posted_time_unknown_metadata_only"));
        }
        let attr = &v["attribution"];
        if !snapshot::only(
            attr,
            "authorId displayName kind originalAuthorId originalAuthorName",
        ) || !snapshot::text(&attr["displayName"], 1000)
            || ["originalAuthorId", "originalAuthorName"]
                .iter()
                .any(|k| attr.get(*k).is_some_and(|s| !snapshot::text(s, 1000)))
            || !matches!(
                attr["kind"].as_str(),
                Some("original" | "reblog" | "forwarded" | "reply" | "system")
            )
            || !snapshot::valid(&v["snapshot"], provider.as_str())
        {
            return Err(Invalid::Post);
        }
        let author_id = identity(&attr["authorId"])?;
        let selected = scope.authors().contains(&author_id);
        let provenance_only = req
            .source()
            .authors
            .iter()
            .find(|a| a.id == author_id)
            .is_some_and(|a| a.provenance_only == Some(true));
        let reason = scope.excludes(Candidate {
            author_id,
            kind: identity(&attr["kind"])?,
            posted_ms: posted,
            completeness: identity(&v["completeness"])?,
        });
        let key = req.key(identity(&v["remoteId"])?)?;
        Ok(Details {
            before_window: posted.is_some_and(|n| n < scope.window().start),
            selected,
            observation: Observation {
                key,
                remote: self.0,
                reason,
                provenance_only,
            },
        })
    }
}
