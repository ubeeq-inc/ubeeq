use super::*;
use serde_json::{from_value, json};

fn policy() -> Policy {
    from_value(
        json!({"label":"Fixture","announce":false,"publish":{"carousel":true},
        "aiLabel":{"carouselPrecision":"whole-carousel"},"limits":{}}),
    )
    .unwrap()
}

#[test]
fn static_success_never_implies_account_authority() {
    let input = Input {
        platform: "example".into(),
        media_types: vec!["carousel".into()],
        ai_disclosures: vec!["none".into(), "assisted".into()],
        ..Default::default()
    };
    let result = review(&input, &policy());
    assert!(result.ok && result.static_checks.ok && !result.admission.checked);
    assert_eq!(result.issues.len(), 1);
    assert_eq!(result.issues[0].severity, Severity::Warning);
}

#[test]
fn check_one_publication_in_utf16_and_round_positive_mebibytes() {
    let mut policy = policy();
    policy.limits.media = Some(Media {
        maximum_items: Some(1),
        maximum_caption_characters: Some(2),
        allowed_mime_types: Some(vec!["video/*".into()]),
        maximum_bytes: Some(1_572_864),
    });
    let mut input = Input {
        item_count: Some(1),
        caption: Some("🌅".into()),
        mime_types: vec!["video/mp4".into()],
        bytes: Some(1_572_864),
        ..Default::default()
    };
    assert!(review(&input, &policy).ok);
    input.item_count = Some(2);
    input.caption = Some("🌅!".into());
    input.mime_types.push("videography/test".into());
    input.bytes = Some(1_572_865);
    let result = review(&input, &policy);
    assert!(!result.ok);
    assert_eq!(
        result.issues.iter().map(|i| i.code).collect::<Vec<_>>(),
        [
            "maximum_items_exceeded",
            "caption_too_long",
            "unsupported_mime_type",
            "asset_too_large"
        ]
    );
    assert!(result.issues[3].message.ends_with("2 MB."));
    assert_eq!(grouped(10_000_000), "10,000,000");
}

#[test]
fn check_explicit_media_entries_and_keep_private_facts_out_of_messages() {
    let mut policy = policy();
    policy.limits.access = Some(Access {
        requires_rights_attestation: true,
        requires_consent_attestation: true,
        requires_adult_attestation: true,
    });
    let input = Input {
        media_types: vec!["toString".into(), "unknown".into(), "toString".into()],
        admission: Some(Admission {
            policy_blocked: true,
            required_scopes: vec!["private-scope".into()],
            connection_state: Some(Connection::RateLimited),
            ..Default::default()
        }),
        ..Default::default()
    };
    let result = review(&input, &policy);
    assert!(
        !result.ok
            && !result.static_checks.ok
            && result.admission.checked
            && !result.admission.checks.ok
    );
    assert_eq!(result.static_checks.issues.len(), 3);
    assert_eq!(result.admission.checks.issues.len(), 6);
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("private-scope")
    );
    assert!(from_value::<Input>(json!({"platform":"fixture","bytes":-1})).is_err());
    assert!(from_value::<Admission>(json!({"connectionState":"unobserved"})).is_err());
    assert!(from_value::<Admission>(json!({"polcyBlocked":true})).is_err());
}

#[test]
fn fanvue_does_not_infer_attestations_or_override_an_ineligible_policy() {
    use fanvue::*;
    let mut evidence = Evidence {
        ownership_attested: true,
        every_participant_adult_attested: true,
        consent_attested: true,
        ai_generated: false,
        ai_disclosure_confirmed: false,
        real_person_likeness_cleared: true,
        active_safety_hold: false,
        platform_policy: PlatformPolicy::CreatorOwnedRequired,
        connection_mode: ConnectionMode::CreatorOwned,
        media_supported: true,
    };
    assert!(evaluate(evidence).eligible);
    evidence.connection_mode = ConnectionMode::StudioManaged;
    assert_eq!(
        evaluate(evidence).reasons,
        [Reason::CreatorOwnedConnectionRequired]
    );
    evidence.platform_policy = PlatformPolicy::PlatformIneligible;
    evidence.ai_generated = true;
    evidence.consent_attested = false;
    evidence.active_safety_hold = true;
    let decision = evaluate(evidence);
    assert!(!decision.eligible);
    assert_eq!(
        decision.reasons,
        [
            Reason::ActiveSafetyHold,
            Reason::ConsentAttestationRequired,
            Reason::AiDisclosureRequired,
            Reason::PlatformPolicyExcluded
        ]
    );
    assert!(from_value::<Evidence>(json!({"rightsManifestReference":"only"})).is_err());
}
