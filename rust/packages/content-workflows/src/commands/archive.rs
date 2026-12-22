//! Validation of incoming preparation history. Unlike the projection used for
//! reads, an archive can contain incomplete drafts without an active editor.
use super::{objects, presets, validation};
use crate::{
    ReadError::{self, InvalidRecord},
    Scope,
};
use serde_json::Value;
use std::collections::BTreeSet;

fn records<'a>(value: &'a Value, field: &str) -> Result<&'a [Value], ReadError> {
    value[field]
        .as_array()
        .filter(|a| a.len() <= 1000)
        .map(Vec::as_slice)
        .ok_or(InvalidRecord)
}

fn reference(value: &Value, known: &impl Fn(&str, &str) -> bool) -> Result<(), ReadError> {
    let kind = value["kind"]
        .as_str()
        .filter(|s| matches!(*s, "work" | "collection"))
        .ok_or(InvalidRecord)?;
    let key = value["id"].as_str().ok_or(InvalidRecord)?;
    if !known(kind, key) {
        return Err(InvalidRecord);
    }
    Ok(())
}
impl Scope<'_> {
    /// Check untrusted archive structure, settings and references without
    /// projecting a live draft or restoring any grant. The host supplies the
    /// catalog for the same export and its template and timing validator.
    /// A caller must still detach authority before importing any accepted data.
    pub fn check_archive(
        self,
        archive: &Value,
        known: impl Fn(&str, &str) -> bool,
        validate_announcement: impl Fn(&Value) -> bool,
    ) -> Result<(), ReadError> {
        if archive["schemaVersion"] != 1 || archive["destinationBindingsRequireReview"] != true {
            return Err(InvalidRecord);
        }
        let mut ids = BTreeSet::new();
        for d in records(archive, "drafts")? {
            let id = d["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(InvalidRecord)?;
            if !self.owns_draft(d)
                || !ids.insert(id)
                || d["schemaVersion"] != 1
                || !matches!(d["revision"].as_u64(), Some(1..=super::MAX_REVISION))
                || d["state"] != "draft"
                || !d["review"].is_null()
                || !d["entry"].is_object()
                || !d["previews"].is_array()
            {
                return Err(InvalidRecord);
            }
            validation::validate(d).map_err(|_| InvalidRecord)?;
            if !validate_announcement(d) {
                return Err(InvalidRecord);
            }
            for item in d["units"].as_array().ok_or(InvalidRecord)? {
                reference(item, &known)?
            }
            if let Some(target) = d["entry"].get("target").filter(|v| !v.is_null()) {
                reference(target, &known)?
            }
            if let Some(kids) = d["hierarchy"].get("children").filter(|v| !v.is_null()) {
                for child in kids.as_array().ok_or(InvalidRecord)? {
                    reference(child, &known)?
                }
            }
            for item in d["objects"].as_array().ok_or(InvalidRecord)? {
                if let Some(child) = item.get("existingCollection").filter(|v| !v.is_null()) {
                    reference(child, &known)?
                }
                if let Some(body) = item.get("body") {
                    objects::check_body(body).map_err(|_| InvalidRecord)?
                }
            }
        }
        let mut versions = BTreeSet::new();
        for p in records(archive, "presets")? {
            let id = p["id"].as_str().ok_or(InvalidRecord)?;
            let revision = p["revision"].as_u64().ok_or(InvalidRecord)?;
            if !self.owns_preset(p) || !versions.insert((id, revision)) {
                return Err(InvalidRecord);
            }
            presets::check_reusable(p).map_err(|_| InvalidRecord)?;
            if !validate_announcement(p) {
                return Err(InvalidRecord);
            }
        }
        Ok(())
    }
}
