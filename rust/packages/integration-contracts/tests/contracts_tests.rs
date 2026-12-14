use serde_json::{Value, json};
use std::collections::BTreeMap;
use ubeeq_integration_contracts::*;

fn req_id() -> RequestId {
    RequestId::try_new("req_1").unwrap()
}

#[test]
fn target_provider_slug_covers_all_36_and_rejects_ranks_37_to_65() {
    let expected = [
        "vimeo",
        "wordpress",
        "tumblr",
        "deviantart",
        "ghost",
        "discord",
        "flickr",
        "smugmug",
        "youtube",
        "bluesky",
        "mastodon",
        "google_drive",
        "dropbox",
        "notion",
        "webflow",
        "blogger",
        "peertube",
        "patreon",
        "telegram",
        "kit",
        "mailchimp",
        "onedrive",
        "shopify",
        "box",
        "soundcloud",
        "pinterest",
        "instagram",
        "facebook_pages",
        "threads",
        "linkedin",
        "tiktok",
        "slack",
        "pixelfed",
        "micro_blog",
        "fourthwall",
        "transistor",
    ];
    assert_eq!(TargetProviderSlug::ALL.len(), 36);
    for (slug, exp) in TargetProviderSlug::ALL.iter().zip(expected.iter()) {
        let serialized = serde_json::to_string(slug).unwrap();
        assert_eq!(serialized, format!("\"{exp}\""));
        assert_eq!(slug.as_str(), *exp);
        let roundtrip: TargetProviderSlug = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip, *slug);
    }

    // Ranks 37-65 potential platforms must not deserialize
    for rank_37_plus in [
        "\"beehiiv\"",
        "\"substack\"",
        "\"twitch\"",
        "\"spotify\"",
        "\"apple_podcasts\"",
        "\"reddit\"",
        "\"medium\"",
    ] {
        assert!(
            serde_json::from_str::<TargetProviderSlug>(rank_37_plus).is_err(),
            "{rank_37_plus} must be rejected"
        );
    }
}

#[test]
fn product_codes_and_core_enums_match_openapi_wire_strings() {
    assert_eq!(serde_json::to_string(&ProductCode::Ub).unwrap(), "\"UB\"");
    assert_eq!(serde_json::to_string(&ProductCode::Es).unwrap(), "\"ES\"");
    assert_eq!(serde_json::to_string(&ProductCode::Nf).unwrap(), "\"NF\"");
    assert_eq!(serde_json::to_string(&ProductCode::Bp).unwrap(), "\"BP\"");

    assert_eq!(
        serde_json::to_string(&ManifestProductCode::Commercial).unwrap(),
        "\"COMMERCIAL\""
    );

    let outcome_pairs = [
        (OutcomeStatus::Unassessed, "\"Unassessed\""),
        (OutcomeStatus::InProgress, "\"In progress\""),
        (OutcomeStatus::FixturePass, "\"Fixture pass\""),
        (OutcomeStatus::DevPass, "\"Dev pass\""),
        (OutcomeStatus::LiveVerified, "\"Live verified\""),
        (OutcomeStatus::Blocked, "\"Blocked\""),
        (OutcomeStatus::Excluded, "\"Excluded\""),
    ];
    for (variant, wire) in outcome_pairs {
        assert_eq!(serde_json::to_string(&variant).unwrap(), wire);
        assert_eq!(
            serde_json::from_str::<OutcomeStatus>(wire).unwrap(),
            variant
        );
    }

    let reg_modes = [
        (RegistrationMode::ManagedUbeeqApp, "\"managed_ubeeq_app\""),
        (RegistrationMode::CreatorOwnApp, "\"creator_own_app\""),
        (RegistrationMode::PersonalKey, "\"personal_key\""),
        (RegistrationMode::SitePassword, "\"site_password\""),
        (RegistrationMode::BotToken, "\"bot_token\""),
        (
            RegistrationMode::IncomingWebhookUrl,
            "\"incoming_webhook_url\"",
        ),
    ];
    for (mode, wire) in reg_modes {
        assert_eq!(serde_json::to_string(&mode).unwrap(), wire);
        assert_eq!(
            serde_json::from_str::<RegistrationMode>(wire).unwrap(),
            mode
        );
    }

    assert_eq!(JobState::ALL.len(), 14);
    let expected_job_states = [
        "prepared",
        "awaiting_approval",
        "scheduled",
        "queued",
        "running",
        "verifying",
        "succeeded",
        "retry_wait",
        "requires_action",
        "uncertain",
        "cancel_requested",
        "cancelled",
        "failed",
        "handed_off",
    ];
    for (state, wire) in JobState::ALL.iter().zip(expected_job_states.iter()) {
        assert_eq!(state.as_str(), *wire);
        assert_eq!(serde_json::to_string(state).unwrap(), format!("\"{wire}\""));
    }

    assert_eq!(RemoteState::ALL.len(), 6);
    let expected_remote_states = [
        "draft",
        "processing",
        "private",
        "public",
        "withdrawn",
        "unknown",
    ];
    for (state, wire) in RemoteState::ALL.iter().zip(expected_remote_states.iter()) {
        assert_eq!(state.as_str(), *wire);
        assert_eq!(serde_json::to_string(state).unwrap(), format!("\"{wire}\""));
    }

    assert_eq!(StepOutcomeKind::ALL.len(), 7);
    let expected_outcome_kinds = [
        "completed_with_receipt",
        "continue_with_checkpoint",
        "retry_after",
        "reconnect_required",
        "policy_blocked",
        "uncertain_outcome",
        "terminal_failure",
    ];
    for (kind, wire) in StepOutcomeKind::ALL
        .iter()
        .zip(expected_outcome_kinds.iter())
    {
        assert_eq!(kind.as_str(), *wire);
        assert_eq!(serde_json::to_string(kind).unwrap(), format!("\"{wire}\""));
    }
}

#[test]
fn step_outcome_all_seven_variants_and_disposition_roundtrip() {
    let outcomes = [
        StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_1".to_string(),
                remote_version: Some("v2".to_string()),
                observed_remote_state: RemoteState::Draft,
                observed_visibility: VisibilityLevel::Private,
                verified_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        },
        StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "inbox_99".to_string(),
                remote_version: None,
                observed_remote_state: RemoteState::Processing,
                observed_visibility: VisibilityLevel::Private,
                verified_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
                disposition: ReceiptDisposition::HandedOff,
                provenance: BTreeMap::new(),
            },
        },
        StepOutcome::ContinueWithCheckpoint {
            checkpoint: StepCheckpoint {
                stage: NonEmptyString::try_new("tus_chunk").unwrap(),
                cursor: None,
                uploaded_offset: Some(1024),
                total_bytes: Some(4096),
                ticket_ref: Some("ticket_1".to_string()),
                last_confirmed_item: None,
                state: BTreeMap::new(),
            },
            next_due_after_seconds: Some(5),
        },
        StepOutcome::RetryAfter {
            retry_after_seconds: 30,
            reason_code: NonEmptyString::try_new("RATE_LIMITED").unwrap(),
            message: "Slow down".to_string(),
            checkpoint: None,
        },
        StepOutcome::ReconnectRequired {
            reason_code: NonEmptyString::try_new("TOKEN_REVOKED").unwrap(),
            message: "Reconnect needed".to_string(),
            missing_scopes: vec!["upload".to_string()],
        },
        StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("PRIVATE_ORIGINAL_BLOCKED").unwrap(),
            message: "Cannot mint public URL".to_string(),
            remediation: Some("Use streaming upload".to_string()),
        },
        StepOutcome::UncertainOutcome {
            reason_code: NonEmptyString::try_new("TIMEOUT_AFTER_SUBMIT").unwrap(),
            message: "Response timed out".to_string(),
            reconciliation_hint: Some(ReconciliationHint {
                remote_id: None,
                ticket_ref: Some("tkt_1".to_string()),
                provider_idempotency_key: Some("idem_1".to_string()),
                last_confirmed_offset: Some(2048),
            }),
        },
        StepOutcome::TerminalFailure {
            error: IntegrationError::unprocessable_entity(
                "UNSUPPORTED_AUDIENCE",
                "Audience not supported",
                req_id(),
            ),
            observed_remote_state: Some(RemoteState::Unknown),
        },
    ];

    let expected_kinds = [
        StepOutcomeKind::CompletedWithReceipt,
        StepOutcomeKind::CompletedWithReceipt,
        StepOutcomeKind::ContinueWithCheckpoint,
        StepOutcomeKind::RetryAfter,
        StepOutcomeKind::ReconnectRequired,
        StepOutcomeKind::PolicyBlocked,
        StepOutcomeKind::UncertainOutcome,
        StepOutcomeKind::TerminalFailure,
    ];

    for (outcome, expected_kind) in outcomes.iter().zip(expected_kinds.iter()) {
        assert_eq!(outcome.kind(), *expected_kind);
        let serialized = serde_json::to_string(outcome).unwrap();
        let parsed: StepOutcome = serde_json::from_str(&serialized).unwrap();
        assert_eq!(&parsed, outcome);
    }
}

#[test]
fn integration_error_explicitly_emits_null_next_action() {
    let err = IntegrationError::bad_request("BAD_REQUEST", "Invalid field", req_id());
    let val: Value = serde_json::to_value(&err).unwrap();
    let obj = val.as_object().unwrap();
    assert!(obj.contains_key("nextAction"));
    assert_eq!(obj.get("nextAction"), Some(&Value::Null));
    assert_eq!(err.http_status(), 400);

    let roundtrip: IntegrationError = serde_json::from_value(val).unwrap();
    assert_eq!(roundtrip, err);

    // Unknown field rejected
    let bad = json!({
        "code": "BAD_REQUEST",
        "message": "Invalid",
        "retryable": false,
        "requestId": "req_1",
        "nextAction": null,
        "extra": 1
    });
    assert!(serde_json::from_value::<IntegrationError>(bad).is_err());
}

#[test]
fn approval_record_and_provider_capability_summary_roundtrip() {
    let approval = ApprovalRecord {
        id: ApprovalId::try_new("apr_1").unwrap(),
        preview_id: PreviewId::try_new("prv_1").unwrap(),
        digest: "sha256:abc".to_string(),
        organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
        work_id: WorkId::try_new("work_1").unwrap(),
        work_revision: "rev_7".to_string(),
        application_id: None,
        destination_id: DestinationId::try_new("dst_1").unwrap(),
        audience: VisibilityLevel::Organization,
        approved_by: ActorId::try_new("act_1").unwrap(),
        approved_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
    };
    let val = serde_json::to_value(&approval).unwrap();
    assert_eq!(val.get("applicationId"), Some(&Value::Null));
    assert_eq!(val.get("organizationId"), Some(&json!("org_1")));
    assert_eq!(
        serde_json::from_value::<ApprovalRecord>(val).unwrap(),
        approval
    );

    let summary = ProviderCapabilitySummary {
        provider_id: ProviderId::try_new("INT-01").unwrap(),
        provider: TargetProviderSlug::Vimeo,
        display_name: "Vimeo".to_string(),
        priority: PriorityTier::P1,
        product_code: ManifestProductCode::Ub,
        fit: FitRating::High,
        availability: AvailabilityState::Available,
        owner_model: OwnerModel::Creator,
        registration_modes: vec![
            RegistrationMode::ManagedUbeeqApp,
            RegistrationMode::CreatorOwnApp,
        ],
        plan_eligibility: PlanEligibility {
            eligible: true,
            requires_paid_plan_for_own_app: false,
            minimum_plan_code: None,
        },
        feature_gates: ProviderFeatureGates {
            discovery: false,
            challenges: false,
            organizations: false,
            organization_approval_gate_default: false,
            linkedin_organization_publishing: false,
            adult_assurance_required: false,
        },
        limits: ProviderLimits {
            max_file_bytes: 1024 * 1024 * 100,
            max_items_per_batch: 10,
            max_caption_chars: Some(500),
            requests_per_minute: 60,
        },
        accepted_media: vec!["video/mp4".to_string()],
        audiences: vec![VisibilityLevel::Private, VisibilityLevel::Unlisted],
        readiness: ProviderReadiness::Ready,
        reason_codes: vec![],
        operations: vec![ProviderOperationCapability {
            operation: NonEmptyString::try_new("publish").unwrap(),
            enabled: true,
            customer_enabled: true,
            operator_visible: true,
            status: OutcomeStatus::FixturePass,
            policy_gates: vec![],
            reason_code: None,
            preserved_existing_behavior: Some(true),
        }],
        operator_diagnostics: None,
    };
    let summary_val = serde_json::to_value(&summary).unwrap();
    assert_eq!(summary_val.get("operatorDiagnostics"), Some(&Value::Null));
    assert_eq!(summary_val.get("displayName"), Some(&json!("Vimeo")));
    assert_eq!(summary_val.get("priority"), Some(&json!("P1")));
    assert_eq!(
        serde_json::from_value::<ProviderCapabilitySummary>(summary_val).unwrap(),
        summary
    );
}

#[test]
fn tagged_operation_request_all_22_variants_and_strict_rejections() {
    let sample_variants = vec![
        json!({
            "schemaVersion": "1", "operation": "create", "provider": "vimeo",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [{"id": "a1", "version": "1"}],
            "visibility": "private", "notify": false, "subscriberEmail": false, "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "draft", "provider": "wordpress",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [],
            "visibility": "private", "notify": false, "subscriberEmail": false, "metadata": {"title": "Draft"}
        }),
        json!({
            "schemaVersion": "1", "operation": "publish", "provider": "vimeo",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [{"id": "a1", "version": "1", "role": "video"}],
            "visibility": "private", "notify": false, "subscriberEmail": false, "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "schedule", "provider": "tumblr",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [], "visibility": "private", "notify": false,
            "subscriberEmail": false, "scheduledAt": "2026-12-20T12:00:00Z", "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "update", "provider": "wordpress",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "2", "remoteReceiptId": "rcp_1", "expectedRemoteVersion": "v1",
            "visibility": "private", "notify": false, "subscriberEmail": false, "assets": [], "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "remote_update", "provider": "ghost",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "2", "remoteReceiptId": "rcp_1", "expectedRemoteVersion": "v1",
            "visibility": "private", "notify": false, "subscriberEmail": false, "assets": [], "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "withdraw", "provider": "wordpress",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "2", "remoteReceiptId": "rcp_1", "expectedRemoteVersion": "v1",
            "confirmWithdraw": true
        }),
        json!({
            "schemaVersion": "1", "operation": "delete", "provider": "vimeo",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "2", "remoteReceiptId": "rcp_1", "expectedRemoteVersion": "v1",
            "confirmDelete": true
        }),
        json!({
            "schemaVersion": "1", "operation": "remote_delete", "provider": "micro_blog",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "2", "remoteReceiptId": "rcp_1", "expectedRemoteVersion": "v1",
            "confirmDelete": true
        }),
        json!({
            "schemaVersion": "1", "operation": "handoff", "provider": "tiktok",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [], "visibility": "private", "notify": false,
            "subscriberEmail": false, "rightsConfirmed": true, "creatorConfirmed": true
        }),
        json!({
            "schemaVersion": "1", "operation": "comment", "provider": "discord",
            "connectionId": "con_1", "destinationId": "dst_1", "remoteReceiptId": "rcp_1",
            "body": "Hello"
        }),
        json!({
            "schemaVersion": "1", "operation": "membership_sync", "provider": "patreon",
            "connectionId": "con_1", "destinationId": "dst_1", "campaignId": "camp_1",
            "consentedIdentityMappingId": "map_1", "dryRun": true
        }),
        json!({
            "schemaVersion": "1", "operation": "announcement_import", "provider": "patreon",
            "connectionId": "con_1", "destinationId": "dst_1", "remoteIds": ["ann_1"]
        }),
        json!({
            "schemaVersion": "1", "operation": "engagement_read", "provider": "youtube",
            "connectionId": "con_1", "destinationId": "dst_1", "remoteReceiptId": "rcp_1"
        }),
        json!({
            "schemaVersion": "1", "operation": "engagement_write", "provider": "bluesky",
            "connectionId": "con_1", "destinationId": "dst_1", "remoteReceiptId": "rcp_1",
            "expectedRemoteVersion": "cid_1", "action": "reply"
        }),
        json!({
            "schemaVersion": "1", "operation": "organization_publish", "provider": "linkedin",
            "connectionId": "con_1", "destinationId": "dst_1", "organizationId": "org_1",
            "workId": "w1", "workRevision": "1", "assets": [], "visibility": "organization",
            "notify": false, "subscriberEmail": false, "metadata": {}
        }),
        json!({
            "schemaVersion": "1", "operation": "newsletter_send", "provider": "ghost",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "visibility": "subscribers", "notify": true,
            "subscriberEmail": true, "confirmDelivery": true
        }),
        json!({
            "schemaVersion": "1", "operation": "direct_post", "provider": "telegram",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "assets": [], "visibility": "channel",
            "notify": false, "subscriberEmail": false
        }),
        json!({
            "schemaVersion": "1", "operation": "schedule_or_send_broadcast", "provider": "kit",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "visibility": "subscribers", "notify": false,
            "subscriberEmail": false, "confirmBroadcastDelivery": false
        }),
        json!({
            "schemaVersion": "1", "operation": "campaign_send_or_schedule", "provider": "mailchimp",
            "connectionId": "con_1", "destinationId": "dst_1", "workId": "w1",
            "workRevision": "1", "visibility": "subscribers", "notify": false,
            "subscriberEmail": false, "confirmCampaignDelivery": false
        }),
        json!({
            "schemaVersion": "1", "operation": "catalogue_import", "provider": "flickr",
            "connectionId": "con_1", "destinationId": "dst_1", "inventoryId": "inv_1",
            "itemIds": ["item_1"]
        }),
        json!({
            "schemaVersion": "1", "operation": "source_migration", "provider": "flickr",
            "connectionId": "con_1", "destinationId": "dst_1", "inventoryId": "inv_1",
            "itemIds": ["item_1"], "importMode": "approved_source_copy"
        }),
    ];

    assert_eq!(sample_variants.len(), TaggedOperationName::ALL.len());
    for (idx, sample) in sample_variants.iter().enumerate() {
        let parsed: TaggedOperationRequest = serde_json::from_value(sample.clone())
            .unwrap_or_else(|e| panic!("variant {idx} failed to deserialize: {e}"));
        assert_eq!(parsed.operation_name(), TaggedOperationName::ALL[idx]);
        let roundtrip_val = serde_json::to_value(&parsed).unwrap();
        assert_eq!(roundtrip_val, *sample);
    }

    // 1. Unknown field rejection
    let mut with_unknown = sample_variants[2].clone();
    with_unknown["unexpectedFlag"] = json!(true);
    assert!(serde_json::from_value::<TaggedOperationRequest>(with_unknown).is_err());

    // 2. Missing schemaVersion or wrong schemaVersion
    let mut missing_ver = sample_variants[2].clone();
    missing_ver.as_object_mut().unwrap().remove("schemaVersion");
    assert!(serde_json::from_value::<TaggedOperationRequest>(missing_ver).is_err());
    let mut bad_ver = sample_variants[2].clone();
    bad_ver["schemaVersion"] = json!("2");
    assert!(serde_json::from_value::<TaggedOperationRequest>(bad_ver).is_err());

    // 3. Missing visibility / notify / subscriberEmail (never inferred!)
    for omitted in ["visibility", "notify", "subscriberEmail"] {
        let mut mutated = sample_variants[2].clone();
        mutated.as_object_mut().unwrap().remove(omitted);
        assert!(
            serde_json::from_value::<TaggedOperationRequest>(mutated).is_err(),
            "missing {omitted} must be rejected"
        );
    }

    // 4. Missing remoteReceiptId / expectedRemoteVersion on existing-output mutation
    for omitted in ["remoteReceiptId", "expectedRemoteVersion"] {
        let mut mutated = sample_variants[4].clone();
        mutated.as_object_mut().unwrap().remove(omitted);
        assert!(
            serde_json::from_value::<TaggedOperationRequest>(mutated).is_err(),
            "missing {omitted} must be rejected on update"
        );
    }

    // 5. Empty ID rejection
    for empty_field in ["connectionId", "destinationId", "workId", "workRevision"] {
        let mut mutated = sample_variants[2].clone();
        mutated[empty_field] = json!("");
        assert!(
            serde_json::from_value::<TaggedOperationRequest>(mutated).is_err(),
            "empty {empty_field} must be rejected"
        );
    }

    // 6. minItems: 1 enforcement
    let mut empty_remote_ids = sample_variants[12].clone();
    empty_remote_ids["remoteIds"] = json!([]);
    assert!(serde_json::from_value::<TaggedOperationRequest>(empty_remote_ids).is_err());

    let mut empty_item_ids = sample_variants[20].clone();
    empty_item_ids["itemIds"] = json!([]);
    assert!(serde_json::from_value::<TaggedOperationRequest>(empty_item_ids).is_err());

    let empty_import = json!({
        "inventoryId": "inv_1",
        "items": [],
        "importMode": "reference_only"
    });
    assert!(serde_json::from_value::<ImportInventoryItemsRequest>(empty_import).is_err());
}

#[test]
fn checked_wrappers_and_dyn_traits_validate_inputs() {
    assert!(LocalReturnPath::try_new("/studio/integrations").is_ok());
    assert!(LocalReturnPath::try_new("//evil.example/steal").is_err());
    assert!(LocalReturnPath::try_new("https://evil.example/steal").is_err());
    assert!(LocalReturnPath::try_new("/\\evil").is_err());

    assert!(ProviderId::try_new("INT-01").is_ok());
    assert!(ProviderId::try_new("INT-36").is_ok());
    assert!(ProviderId::try_new("INT-1").is_err());
    assert!(ProviderId::try_new("EXT-01").is_err());

    assert!(LabelString::try_new("x".repeat(120)).is_ok());
    assert!(LabelString::try_new("x".repeat(121)).is_err());
    assert!(LabelString::try_new("   ").is_err());

    // Confirm AuthorizedHttpPort & IntegrationProvider are dyn-compatible
    let port: &dyn AuthorizedHttpPort = &RejectingAuthorizedHttpPort;
    let ctx = ConnectionSetupContext {
        product_code: ProductCode::Ub,
        tenant_id: TenantId::try_new("t1").unwrap(),
        creator_id: CreatorId::try_new("c1").unwrap(),
        cell_id: CellId::try_new("cell-a").unwrap(),
        registration_mode: RegistrationMode::ManagedUbeeqApp,
        actor_id: ActorId::try_new("a1").unwrap(),
        correlation_id: req_id(),
        instance_url: None,
        callback_url: "https://api.example.invalid/oauth/integrations/vimeo/callback".to_string(),
        http: port,
    };
    let _ = ctx.callback_url;
}

#[test]
fn iso_timestamp_rejects_utf8_boundary_and_canonical_json_errors_map_to_400() {
    // Non-ASCII UTF-8 strings that previously sliced &value[19..] inside multi-byte 'é' must return Err cleanly
    for bad in [
        "2026-12-14T00:00:0é",
        "2026-12-14T00:00:0é0",
        " 2026-12-14T00:00:00Z",
        "2026-12-14T00:00:00Z ",
        "2026-12-14T00:00:00",
        "2026-12-14T00:00:00.Z",
        "2026-12-14T00:00:00+00:xx",
        "abcd-ef-ghTij:kl:mnZ",
    ] {
        assert!(
            IsoTimestamp::try_new(bad).is_err(),
            "timestamp '{bad}' must return Err without panicking"
        );
    }

    // Serde deserialization of TaggedOperationRequest and SubmitOperationRequest must return Err, not panic
    let bad_schedule = json!({
        "schemaVersion": "1",
        "operation": "schedule",
        "provider": "tumblr",
        "connectionId": "con_1",
        "destinationId": "dst_1",
        "workId": "w1",
        "workRevision": "1",
        "assets": [],
        "visibility": "private",
        "notify": false,
        "subscriberEmail": false,
        "scheduledAt": "2026-12-14T00:00:0é",
        "metadata": {}
    });
    assert!(serde_json::from_value::<TaggedOperationRequest>(bad_schedule).is_err());

    let bad_submit = json!({
        "previewId": "prv_1",
        "digest": "sha256:abc",
        "intent": "confirm",
        "scheduledAt": "2026-12-14T00:00:0é0"
    });
    assert!(serde_json::from_value::<SubmitOperationRequest>(bad_submit).is_err());

    // Valid RFC3339 timestamps
    for ok in [
        "2026-12-14T00:00:00Z",
        "2026-12-14t00:00:00z",
        "2026-12-14T00:00:00.123456Z",
        "2026-12-14T00:00:00+00:00",
        "2026-12-14T00:00:00.5-05:00",
    ] {
        assert!(IsoTimestamp::try_new(ok).is_ok(), "'{ok}' must succeed");
    }

    // CANONICAL_JSON_* error codes map to HTTP 400
    for code in [
        "CANONICAL_JSON_NON_FINITE",
        "CANONICAL_JSON_NUMBER",
        "CANONICAL_JSON_STRING",
        "CANONICAL_JSON_KEY",
    ] {
        let err = IntegrationError::bad_request(code, "Canonical JSON error", req_id());
        assert_eq!(err.http_status(), 400, "{code} must map to 400");
    }

    // AMBIGUOUS_INSTALLATION maps to HTTP 409
    assert_eq!(
        IntegrationError::conflict("AMBIGUOUS_INSTALLATION", "Ambiguous", req_id(), None)
            .http_status(),
        409
    );
}

#[test]
fn iso_timestamp_enforces_gregorian_calendar_time_and_offset_bounds() {
    for invalid in [
        // Invalid months
        "2026-00-14T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-99-99T99:99:99Z",
        // Invalid days
        "2026-12-00T00:00:00Z",
        "2026-12-32T00:00:00Z",
        "2026-04-31T00:00:00Z",
        "2026-06-31T00:00:00Z",
        "2026-09-31T00:00:00Z",
        "2026-11-31T00:00:00Z",
        // Leap year rules
        "2026-02-29T00:00:00Z",
        "2026-02-30T00:00:00Z",
        "1900-02-29T00:00:00Z",
        "2100-02-29T00:00:00Z",
        // Invalid times
        "2026-12-14T24:00:00Z",
        "2026-12-14T25:00:00Z",
        "2026-12-14T00:60:00Z",
        "2026-12-14T00:00:60Z",
        "2026-12-14T00:00:61Z",
        // Invalid offsets
        "2026-12-14T00:00:00+24:00",
        "2026-12-14T00:00:00-24:00",
        "2026-12-14T00:00:00+99:99",
        "2026-12-14T00:00:00-00:60",
        "2026-12-14T00:00:00+00:60",
    ] {
        assert!(
            IsoTimestamp::try_new(invalid).is_err(),
            "'{invalid}' must be rejected by IsoTimestamp::try_new"
        );
        let submit = json!({
            "previewId": "prv_1",
            "digest": "sha256:abc",
            "intent": "confirm",
            "scheduledAt": invalid
        });
        assert!(
            serde_json::from_value::<SubmitOperationRequest>(submit).is_err(),
            "'{invalid}' must be rejected by SubmitOperationRequest serde"
        );
        let op = json!({
            "schemaVersion": "1",
            "operation": "schedule",
            "provider": "tumblr",
            "connectionId": "con_1",
            "destinationId": "dst_1",
            "workId": "w1",
            "workRevision": "1",
            "assets": [],
            "visibility": "private",
            "notify": false,
            "subscriberEmail": false,
            "scheduledAt": invalid,
            "metadata": {}
        });
        assert!(
            serde_json::from_value::<TaggedOperationRequest>(op).is_err(),
            "'{invalid}' must be rejected by TaggedOperationRequest serde"
        );
    }

    for valid in [
        "0000-01-01T00:00:00Z",
        "9999-12-31T23:59:59Z",
        "2000-02-29T23:59:59Z",
        "2024-02-29T12:34:56.789+05:30",
        "2026-12-14T00:00:00-00:00",
        "2026-12-14T23:59:59+23:59",
        "2026-12-14T00:00:00-23:59",
    ] {
        assert!(
            IsoTimestamp::try_new(valid).is_ok(),
            "'{valid}' must be accepted by IsoTimestamp::try_new"
        );
    }
}
