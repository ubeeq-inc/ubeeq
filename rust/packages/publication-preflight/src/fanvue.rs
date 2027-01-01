//! Evaluate the supplied Fanvue rights facts. The host validates the
//! evidence, approved assets, version, revocation and expiration first.
//! No age, permission or identity is inferred from content or labels.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConnectionMode {
    StudioManaged,
    CreatorOwned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlatformPolicy {
    Eligible,
    CreatorOwnedRequired,
    PlatformIneligible,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub ownership_attested: bool,
    pub every_participant_adult_attested: bool,
    pub consent_attested: bool,
    pub ai_generated: bool,
    pub ai_disclosure_confirmed: bool,
    pub real_person_likeness_cleared: bool,
    pub active_safety_hold: bool,
    pub platform_policy: PlatformPolicy,
    pub connection_mode: ConnectionMode,
    pub media_supported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Reason {
    ActiveSafetyHold,
    OwnershipAttestationRequired,
    AdultAttestationRequired,
    ConsentAttestationRequired,
    AiDisclosureRequired,
    LikenessClearanceRequired,
    PlatformPolicyExcluded,
    CreatorOwnedConnectionRequired,
    MediaFormatUnsupported,
}

#[derive(Debug, Serialize)]
pub struct Decision {
    pub eligible: bool,
    pub reasons: Vec<Reason>,
}

/// A reference alone does not attest rights. Hosts requiring a manifest
/// must pass `ownership_attested: false` if they cannot verify it.
pub fn evaluate(facts: Evidence) -> Decision {
    use Reason::*;
    let reasons: Vec<_> = [
        (facts.active_safety_hold, ActiveSafetyHold),
        (!facts.ownership_attested, OwnershipAttestationRequired),
        (
            !facts.every_participant_adult_attested,
            AdultAttestationRequired,
        ),
        (!facts.consent_attested, ConsentAttestationRequired),
        (
            facts.ai_generated && !facts.ai_disclosure_confirmed,
            AiDisclosureRequired,
        ),
        (
            !facts.real_person_likeness_cleared,
            LikenessClearanceRequired,
        ),
        (
            facts.platform_policy == PlatformPolicy::PlatformIneligible,
            PlatformPolicyExcluded,
        ),
        (
            facts.platform_policy == PlatformPolicy::CreatorOwnedRequired
                && facts.connection_mode != ConnectionMode::CreatorOwned,
            CreatorOwnedConnectionRequired,
        ),
        (!facts.media_supported, MediaFormatUnsupported),
    ]
    .into_iter()
    .filter_map(|(blocked, reason)| blocked.then_some(reason))
    .collect();
    Decision {
        eligible: reasons.is_empty(),
        reasons,
    }
}
