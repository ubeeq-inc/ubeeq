//! Wire types for one local review. All policy and admission facts come
//! from the host. Review responses do not grant authority to publish.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Intent {
    #[default]
    Publish,
    Announce,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Precision {
    PerItem,
    WholeCarousel,
    None,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiLabel {
    pub carousel_precision: Precision,
}

#[derive(Deserialize)]
pub struct Rollout {
    pub state: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    pub maximum_items: Option<u64>,
    pub maximum_caption_characters: Option<u64>,
    pub allowed_mime_types: Option<Vec<String>>,
    pub maximum_bytes: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Access {
    pub requires_rights_attestation: bool,
    pub requires_adult_attestation: bool,
    pub requires_consent_attestation: bool,
}

#[derive(Default, Deserialize)]
pub struct Limits {
    pub rollout: Option<Rollout>,
    pub media: Option<Media>,
    pub access: Option<Access>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub label: String,
    pub announce: bool,
    pub publish: BTreeMap<String, bool>,
    pub ai_label: AiLabel,
    pub limits: Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Connected,
    AuthenticationRequired,
    RateLimited,
    TemporarilyUnavailable,
    Disabled,
    Attention,
}

/// Current authority facts for a single connection. An absent admission
/// means that the caller requested a static review only.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Admission {
    pub connection_state: Option<Connection>,
    pub required_scopes: Vec<String>,
    pub granted_scopes: Vec<String>,
    pub policy_blocked: bool,
    pub rights_attested: bool,
    pub adult_attested: bool,
    pub consent_attested: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    pub platform: String,
    #[serde(default)]
    pub intent: Intent,
    #[serde(default)]
    pub media_types: Vec<String>,
    #[serde(default)]
    pub ai_disclosures: Vec<String>,
    /// Items within this publication, excluding other independent Works.
    pub item_count: Option<u64>,
    pub caption: Option<String>,
    #[serde(default)]
    pub mime_types: Vec<String>,
    pub bytes: Option<u64>,
    pub admission: Option<Admission>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Blocking,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Checks {
    pub issues: Vec<Issue>,
    pub ok: bool,
}

impl Checks {
    pub(crate) fn new(issues: Vec<Issue>) -> Self {
        Self {
            ok: !issues.iter().any(|i| i.severity == Severity::Blocking),
            issues,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AdmissionResult {
    pub checked: bool,
    #[serde(flatten)]
    pub checks: Checks,
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub platform: String,
    pub intent: Intent,
    pub issues: Vec<Issue>,
    pub ok: bool,
    #[serde(rename = "static")]
    pub static_checks: Checks,
    pub admission: AdmissionResult,
}
