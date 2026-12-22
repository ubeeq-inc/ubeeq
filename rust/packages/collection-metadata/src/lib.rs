//! Collection metadata planning on a private working copy. This package
//! never opens a network, persistence or credential store. Callers are responsible
//! for scoped reads, fresh permissions and an atomic conditional commit.
mod fields;
mod planner;
mod routes;
pub mod service;

pub use fields::{
    FIELDS, Field, apply_native_metadata, assert_editable_metadata, assert_metadata_patch,
    cells_from_values, description_to_plain_text, field_hash, native_metadata, normalized_metadata,
    plain_description_to_rich_text, project_value, selected_fields,
};
use icu_collator::Collator;
pub use planner::{Direction, metadata_snapshot, plan_metadata};
pub use routes::{reserve_metadata_route, validate_metadata_commit};
use serde_json::{Value, json};
use std::sync::LazyLock;
use ubeeq_runtime_contracts::identity::fingerprint_by;

/// Supply trusted host IDs and UTC timestamps. These values never come from a client command.
pub trait Context {
    fn create_id(&mut self) -> String;
    fn now(&self) -> String;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }
    pub fn to_json(&self) -> Value {
        json!({"code":self.code,"message":self.message})
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

pub fn empty_state() -> Value {
    json!({"revision":0,"initialized":false,"connections":[],"snapshots":[],"proposals":[],
        "provenance":[],"audit":[],"executions":[],"commands":[],"published":{}})
}
pub fn empty_graph() -> Value {
    json!({"revision":0,"routes":[]})
}

/// Match the original server's stable en-US key sort and JSON.stringify.
/// The hash identifies an exact proposal or command, and grants no authority.
pub fn metadata_hash(value: &Value) -> String {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        let locale: icu_locale_core::Locale = "en-US".parse().expect("static metadata locale");
        Collator::try_new(locale.into(), Default::default()).expect("compiled English collator")
    });
    fingerprint_by(value, |a, b| COLLATOR.compare(a, b))
}

fn increment(revision: &Value) -> Result<u64> {
    let old = if revision.is_null() {
        0
    } else {
        revision.as_u64().ok_or_else(stale)?
    };
    if old >= 9_007_199_254_740_991 {
        return Err(stale());
    }
    Ok(old + 1)
}
fn stale() -> Error {
    Error::new(
        "stale_revision",
        "Metadata configuration changed. Refresh before retrying.",
    )
}
