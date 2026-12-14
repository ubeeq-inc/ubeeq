mod common;

use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use ubeeq_integration_contracts::*;
use ubeeq_integration_runtime::*;

fn extract_state_param(auth_url: &str) -> String {
    let parsed = url::Url::parse(auth_url).unwrap();
    parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.to_string())
        .unwrap()
}

fn base_work(creator: &str) -> WorkAuthoritySnapshot {
    WorkAuthoritySnapshot {
        work_id: WorkId::try_new("work_1").unwrap(),
        work_revision: NonEmptyString::try_new("1").unwrap(),
        owner_creator_id: CreatorId::try_new(creator).unwrap(),
        organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
        assets: vec![],
        content_classification: None,
        ai_labels: vec![],
        rights_attested: true,
        adult_attested: true,
        consent_attested: true,
        violence_or_exploitation_signal: false,
        nudity_signal: None,
        adult_subject_assurance_confirmed: Some(true),
        detected_min_age_estimate: Some(25.0),
        age_detection_confidence: Some(0.95),
        trademark_or_deceptive_claim_signal: false,
        text_safety_flags: vec![],
        is_organization_publication: Some(true),
        organization_approval_required: Some(true),
        publication_approved_by_admin: Some(true),
        approved_work_revision: None,
        approved_digest: None,
        approved_application_id: None,
        approved_destination_id: None,
        approved_audience: None,
    }
}

#[tokio::test]
async fn suite_5_policy_pillars_and_multi_tenant_product_cell_isolation() {
    let h = make_harness(TargetProviderSlug::Vimeo);

    // 1. Multi-tenant, multi-cell, multi-creator, inactive & unrelated user isolation
    let ctx_t1_c1 = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c1", "act_1");
    let ctx_t2_c1 = make_actor_ctx(ProductCode::Es, "t2", "cell-a", "c1", "act_1");
    let ctx_t1_cell_b = make_actor_ctx(ProductCode::Es, "t1", "cell-b", "c1", "act_1");
    let ctx_t1_unrelated = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c2", "act_unrelated");

    let cap_es = make_capability(
        ProductCode::Es,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        true,
    );
    h.authority.set_actor_authority(
        ProductCode::Es,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(cap_es.clone(), true, false),
    );
    h.authority.set_actor_authority(
        ProductCode::Es,
        "t1",
        "act_unrelated",
        TargetProviderSlug::Vimeo,
        default_authority(cap_es.clone(), true, false),
    );
    h.authority
        .set_capabilities(ProductCode::Es, vec![cap_es.clone()]);

    let created = h
        .service
        .create_connection(
            &ctx_t1_c1,
            "idem_iso_con",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: Some("pk_iso".to_string()),
            },
        )
        .await
        .unwrap();
    let con_id = match created.body {
        CreateConnectionOutcome::Verified201(c) => c.id,
        _ => panic!("expected 201"),
    };

    // Foreign tenant, foreign cell, and unrelated creator cannot read or mutate con_id
    assert_eq!(
        h.service
            .get_connection(&ctx_t2_c1, &con_id)
            .await
            .unwrap_err()
            .http_status(),
        404
    );
    assert_eq!(
        h.service
            .get_connection(&ctx_t1_cell_b, &con_id)
            .await
            .unwrap_err()
            .http_status(),
        404
    );
    assert_eq!(
        h.service
            .get_connection(&ctx_t1_unrelated, &con_id)
            .await
            .unwrap_err()
            .http_status(),
        404
    );

    // 2. Pillar 1: UB billing-independent mode bypasses paid plan gate; CreatorOwnApp requires paid plan elsewhere
    let ctx_ub = make_actor_ctx(ProductCode::Ub, "t_ub", "cell-a", "c_ub", "act_ub");
    let cap_ub = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        true,
    );
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t_ub",
        "act_ub",
        TargetProviderSlug::Vimeo,
        default_authority(cap_ub, false, true), // own_app_entitled=false, billing_independent=true!
    );
    let ub_app = h
        .service
        .create_application(
            &ctx_ub,
            "idem_ub_app",
            CreateApplicationRequest {
                provider: TargetProviderSlug::Vimeo,
                label: LabelString::try_new("Self-hosted App").unwrap(),
                registration_mode: RegistrationMode::CreatorOwnApp,
                instance_url: None,
                client_id: NonEmptyString::try_new("cid_1").unwrap(),
                client_secret: NonEmptyString::try_new("csec_1").unwrap(),
            },
        )
        .await
        .unwrap();
    assert_eq!(ub_app.status, 201);

    let mut unpaid_es = default_authority(cap_es.clone(), false, false);
    unpaid_es.own_app_entitled = false;
    h.authority.set_actor_authority(
        ProductCode::Es,
        "t1",
        "act_unpaid",
        TargetProviderSlug::Vimeo,
        unpaid_es,
    );
    let ctx_unpaid = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c1", "act_unpaid");
    let plan_err = h
        .service
        .create_application(
            &ctx_unpaid,
            "idem_unpaid_app",
            CreateApplicationRequest {
                provider: TargetProviderSlug::Vimeo,
                label: LabelString::try_new("Unpaid App").unwrap(),
                registration_mode: RegistrationMode::CreatorOwnApp,
                instance_url: None,
                client_id: NonEmptyString::try_new("cid_2").unwrap(),
                client_secret: NonEmptyString::try_new("csec_2").unwrap(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(plan_err.code.as_str(), "PLAN_REQUIRED");

    // 3. Pillar 2: Single-use OAuth attempt, replay rejection, disconnection fence, and identity pinning
    let oauth_start = h
        .service
        .create_connection(
            &ctx_t1_c1,
            "idem_oauth_1",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio/done").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap();
    let challenge = match oauth_start.body {
        CreateConnectionOutcome::Challenge202(ch) => ch,
        _ => panic!("expected 202"),
    };
    let state_param = extract_state_param(&challenge.authorization_url);
    let cb_res = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_param.clone(),
                code: Some("auth_code_1".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(cb_res.status, 303);
    assert!(cb_res.cache_control_no_store);
    let oauth_con_id = cb_res.body.connection_id.unwrap();

    // Replay same OAuth state -> 409 OAUTH_STATE_ALREADY_USED
    let replay_err = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_param,
                code: Some("auth_code_1".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(replay_err.http_status(), 409);
    assert_eq!(replay_err.code.as_str(), "OAUTH_STATE_ALREADY_USED");

    // Reauthorize with changed remote subject -> 409 IDENTITY_MISMATCH (never auto-rebind)
    let reauth = h
        .service
        .reauthorize_connection(
            &ctx_t1_c1,
            &oauth_con_id,
            "idem_reauth_1",
            "\"rev:1\"",
            ReauthorizeConnectionRequest {
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio/reauth").unwrap(),
                application_id: None,
            },
        )
        .await
        .unwrap();
    let reauth_state = extract_state_param(&reauth.body.authorization_url);
    h.mock_provider.state.lock().unwrap().next_exchange_grant = Some(EstablishedGrant {
        issuer: "https://auth.example.invalid".to_string(),
        installation_id: Some("inst_1".to_string()),
        remote_subject_id: "sub_DIFFERENT_USER".to_string(),
        remote_handle: Some("@other".to_string()),
        granted_scopes: vec!["write".to_string()],
        access_token: Some("tok_other".to_string()),
        refresh_token: None,
        token_secret: None,
        api_key: None,
        expires_at: None,
    });
    let id_mismatch = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: reauth_state,
                code: Some("code_diff".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(id_mismatch.code.as_str(), "IDENTITY_MISMATCH");

    // Late callback after disconnectConnection cannot resurrect disconnected connection (revocation_generation fence)
    h.mock_provider.state.lock().unwrap().next_exchange_grant = None;
    let reauth2 = h
        .service
        .reauthorize_connection(
            &ctx_t1_c1,
            &oauth_con_id,
            "idem_reauth_2",
            "\"rev:1\"",
            ReauthorizeConnectionRequest {
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio/reauth2").unwrap(),
                application_id: None,
            },
        )
        .await
        .unwrap();
    let reauth2_state = extract_state_param(&reauth2.body.authorization_url);
    let disc = h
        .service
        .disconnect_connection(&ctx_t1_c1, &oauth_con_id, "idem_disc_1", "\"rev:1\"")
        .await
        .unwrap();
    assert!(disc.body.fenced);
    let late_cb = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: reauth2_state,
                code: Some("code_late".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(late_cb.code.as_str(), "CONNECTION_DISCONNECTED");

    // Serialized refresh lease
    let refreshed = h
        .service
        .refresh_connection_grant(&ctx_t1_c1, &con_id, "worker_ref_1")
        .await
        .unwrap();
    assert_eq!(refreshed.revision, 3);

    // 4. Pillar 4: Cross-creator sharing, shared admin recheck, and independent detach
    let c2 = CreatorId::try_new("c2").unwrap();
    h.authority.set_shared_admin_denied("act_1", "c2", true);
    let shared_denied = h
        .service
        .update_connection(
            &ctx_t1_c1,
            &con_id,
            "idem_share_deny",
            "\"rev:3\"",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Shared").unwrap(),
                shared_creator_ids: Some(vec![ctx_t1_c1.creator_id.clone(), c2.clone()]),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        shared_denied.code.as_str(),
        "SHARED_ADMIN_AUTHORITY_REQUIRED"
    );

    h.authority.set_shared_admin_denied("act_1", "c2", false);
    let shared_ok = h
        .service
        .update_connection(
            &ctx_t1_c1,
            &con_id,
            "idem_share_ok",
            "\"rev:3\"",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Shared").unwrap(),
                shared_creator_ids: Some(vec![ctx_t1_c1.creator_id.clone(), c2.clone()]),
            },
        )
        .await
        .unwrap();
    assert_eq!(shared_ok.body.shared_creator_count, 2);

    let after_detach = h
        .service
        .detach_shared_creator(&ctx_t1_c1, &con_id, &c2, "\"rev:4\"")
        .await
        .unwrap();
    assert_eq!(after_detach.body.shared_creator_count, 1);
    assert_eq!(
        after_detach.body.connection.health,
        ConnectionHealth::Healthy
    );

    // 5. Pillar 5 & 6: BP bound approval + invalidation on change
    let ctx_bp = make_actor_ctx(ProductCode::Bp, "t_bp", "cell-a", "c_bp", "act_bp");
    let cap_bp = make_capability(
        ProductCode::Bp,
        TargetProviderSlug::Vimeo,
        false,
        false,
        true,
        false,
    );
    h.authority.set_actor_authority(
        ProductCode::Bp,
        "t_bp",
        "act_bp",
        TargetProviderSlug::Vimeo,
        default_authority(cap_bp.clone(), true, false),
    );
    h.authority.set_capabilities(ProductCode::Bp, vec![cap_bp]);
    let bp_work = base_work("c_bp");
    h.authority.set_work_authority(
        &ctx_bp.scope,
        &WorkId::try_new("work_1").unwrap(),
        bp_work.clone(),
    );

    let bp_con = match h
        .service
        .create_connection(
            &ctx_bp,
            "idem_bp_con",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string(), "w_org".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: Some("pk_bp".to_string()),
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Verified201(c) => c,
        _ => panic!("expected 201"),
    };

    let bp_op: TaggedOperationRequest = serde_json::from_value(json!({
        "schemaVersion": "1", "operation": "organization_publish", "provider": "vimeo",
        "connectionId": bp_con.id.as_str(), "destinationId": "dst_1", "organizationId": "org_1",
        "workId": "work_1", "workRevision": "1", "assets": [], "visibility": "organization",
        "notify": false, "subscriberEmail": false, "metadata": {}
    }))
    .unwrap();
    let bp_prv = h
        .service
        .create_preview(&ctx_bp, "idem_bp_prv", bp_op)
        .await
        .unwrap()
        .body;
    assert!(bp_prv.requires_approval);

    // Submitting without approval fails closed
    assert!(
        h.service
            .submit_operation(
                &ctx_bp,
                "idem_bp_no_apr",
                None,
                SubmitOperationRequest {
                    preview_id: bp_prv.id.clone(),
                    digest: NonEmptyString::try_new(bp_prv.digest.clone()).unwrap(),
                    intent: OperationIntent::Confirm,
                    approval_id: None,
                    scheduled_at: None,
                },
            )
            .await
            .is_err()
    );

    let apr = h
        .service
        .approve_preview(
            &ctx_bp,
            &bp_prv.id,
            "idem_bp_apr",
            "\"rev:1\"",
            ApprovePreviewRequest {
                digest: NonEmptyString::try_new(bp_prv.digest.clone()).unwrap(),
                organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
                work_revision: NonEmptyString::try_new("1").unwrap(),
                application_id: None,
                audience: VisibilityLevel::Organization,
                destination_id: DestinationId::try_new("dst_1").unwrap(),
                note: None,
            },
        )
        .await
        .unwrap()
        .body;

    // Mutate Work revision AFTER approval -> invalidated!
    let mut mutated_work = bp_work;
    mutated_work.work_revision = NonEmptyString::try_new("2").unwrap();
    h.authority.set_work_authority(
        &ctx_bp.scope,
        &WorkId::try_new("work_1").unwrap(),
        mutated_work,
    );
    let apr_invalid = h
        .service
        .submit_operation(
            &ctx_bp,
            "idem_bp_mutated",
            None,
            SubmitOperationRequest {
                preview_id: bp_prv.id.clone(),
                digest: NonEmptyString::try_new(bp_prv.digest.clone()).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: Some(apr.id.clone()),
                scheduled_at: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(apr_invalid.code.as_str(), "APPROVAL_INVALIDATED");

    // 6. NF 18+ adult assurance (0.89 blocked, 0.90 allowed, explicit_sexual rejected, artistic_nudity allowed, discovery: false)
    let cap_nf_ok = make_capability(
        ProductCode::Nf,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );
    let cap_nf_bad_disc = make_capability(
        ProductCode::Nf,
        TargetProviderSlug::Vimeo,
        true,
        false,
        false,
        false,
    );
    let req_id = RequestId::try_new("req_nf").unwrap();

    let mut nf_work = base_work("c_nf");
    nf_work.age_detection_confidence = Some(0.89);
    assert!(
        evaluate_nf_adult_assurance_policy(&nf_work, &cap_nf_ok, VisibilityLevel::Private, &req_id)
            .is_err()
    );

    nf_work.age_detection_confidence = Some(0.90);
    nf_work.nudity_signal = Some("artistic_nudity".to_string());
    assert!(
        evaluate_nf_adult_assurance_policy(&nf_work, &cap_nf_ok, VisibilityLevel::Private, &req_id)
            .is_ok()
    );

    nf_work.nudity_signal = Some("explicit_sexual".to_string());
    assert!(
        evaluate_nf_adult_assurance_policy(&nf_work, &cap_nf_ok, VisibilityLevel::Private, &req_id)
            .is_err()
    );

    nf_work.nudity_signal = None;
    assert!(
        evaluate_nf_adult_assurance_policy(
            &nf_work,
            &cap_nf_bad_disc,
            VisibilityLevel::Private,
            &req_id
        )
        .is_err()
    );
}

#[tokio::test]
async fn suite_6_media_quarantine_webhooks_and_membership_reversal() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c1", "act_1");
    let req_id = RequestId::try_new("req_m").unwrap();

    // 1. Media quarantine: clean success vs infected cleanup vs private original URL block
    let data = b"hello-media-bytes".to_vec();
    let expected_sha = ubeeq_integration_runtime::crypto::sha256_hex(&data);
    let staged = verify_and_stage_import(
        h.media.as_ref(),
        &ctx.scope,
        &ctx.creator_id,
        &QuarantineImportInput {
            expected_sha256: Some(expected_sha.clone()),
            expected_mime: "image/png".to_string(),
            rights_attested: true,
            max_bytes: 1024,
            ttl_seconds: 300,
            chunks: vec![data.clone()],
            scan_status: MediaScanStatus::Clean,
        },
        h.clock.now_iso(),
        &req_id,
    )
    .await
    .unwrap();
    assert_eq!(staged.size_bytes, data.len() as u64);

    // Infected media fails and cleans up quarantine
    let infected = verify_and_stage_import(
        h.media.as_ref(),
        &ctx.scope,
        &ctx.creator_id,
        &QuarantineImportInput {
            expected_sha256: Some(expected_sha),
            expected_mime: "image/png".to_string(),
            rights_attested: true,
            max_bytes: 1024,
            ttl_seconds: 300,
            chunks: vec![data],
            scan_status: MediaScanStatus::Infected,
        },
        h.clock.now_iso(),
        &req_id,
    )
    .await;
    assert!(infected.is_err());
    assert_eq!(h.media.active_quarantine_count(), 1);

    // Private original blocks public URL minting in both HostMediaPort & authorize_outbound_media
    let priv_meta = AuthorizedAssetMeta {
        asset_id: AssetId::try_new("asset_priv").unwrap(),
        version: NonEmptyString::try_new("1").unwrap(),
        sha256: None,
        mime_type: "video/mp4".to_string(),
        size_bytes: 100,
        is_private_original: true,
        scan_status: MediaScanStatus::Clean,
        ai_generated: None,
    };
    h.media
        .put_asset(ctx.scope.clone(), priv_meta.clone(), b"raw".to_vec());
    assert_eq!(
        h.media
            .mint_scoped_derivative_url(&ctx.scope, &priv_meta.asset_id, "1", 60)
            .await
            .unwrap_err()
            .code
            .as_str(),
        "PRIVATE_ORIGINAL_PUBLIC_URL_FORBIDDEN"
    );
    let limits = ProviderLimits {
        max_file_bytes: 10_000,
        max_items_per_batch: 5,
        max_caption_chars: None,
        requests_per_minute: 60,
    };
    let blocked = authorize_outbound_media(&priv_meta, &limits, &["video/mp4".to_string()], true)
        .unwrap_err();
    assert_eq!(blocked.kind(), StepOutcomeKind::PolicyBlocked);

    // 2. Webhooks: HMAC rejection (401), dedup, echo suppression, test_mode isolation, revision ordering, hint read
    let cap = make_capability(
        ProductCode::Es,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );
    h.authority.set_actor_authority(
        ProductCode::Es,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(cap, true, false),
    );
    let conn = match h
        .service
        .create_connection(
            &ctx,
            "idem_wh_con",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: Some("whsec_test_123".to_string()),
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Verified201(c) => c,
        _ => panic!("expected 201"),
    };

    // Seed an existing receipt to test echo suppression and revision ordering
    h.store
        .commit(vec![PersistenceWrite::PutReceiptAndEvent(
            ReceiptAndEventInbox::Receipt(ReceiptRecord {
                scope: ctx.scope.clone(),
                id: ReceiptId::try_new("rcp_known_1").unwrap(),
                job_id: JobId::try_new("job_known_1").unwrap(),
                connection_id: conn.id.clone(),
                creator_id: ctx.creator_id.clone(),
                provider: TargetProviderSlug::Vimeo,
                operation: "publish".to_string(),
                work_id: None,
                remote_id: "rem_1".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                provenance: BTreeMap::new(),
                revision: 1,
            }),
            WriteCondition::MustNotExist,
        )])
        .await
        .unwrap();

    // Bad HMAC -> 401
    let echo_payload = br#"{"deliveryId":"del_1","eventType":"video.updated","remoteId":"rem_1","remoteVersion":"v1","observedRemoteState":"private","providerRevision":2,"testMode":false}"#;
    let bad_wh = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            echo_payload,
            &[("x-signature".to_string(), "deadbeef".to_string())]
                .into_iter()
                .collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(bad_wh.http_status(), 401);

    // Valid HMAC matching receipt -> accepted + echo suppressed
    let sig = ubeeq_integration_runtime::crypto::sign_hmac_sha256(b"whsec_test_123", echo_payload);
    let sig_headers: BTreeMap<String, String> = [("x-signature".to_string(), hex_encode(&sig))]
        .into_iter()
        .collect();
    let ack1 = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            echo_payload,
            &sig_headers,
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(!ack1.body.deduplicated);

    // Duplicate delivery -> deduplicated: true
    let ack2 = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            echo_payload,
            &sig_headers,
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(ack2.body.deduplicated);

    // test_mode isolation: test_mode=true fails against live-only installation
    assert!(
        h.service
            .ingest_webhook(
                TargetProviderSlug::Vimeo,
                echo_payload,
                &sig_headers,
                Some("inst_1"),
                true,
            )
            .await
            .is_err()
    );

    // Unsigned hint -> HintRequiresAuthenticatedRead -> authenticated read before record
    h.mock_provider.state.lock().unwrap().next_hint_only = true;
    let hint_ack = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            br#"{"ping":true}"#,
            &[("x-delivery-id".to_string(), "hint_1".to_string())]
                .into_iter()
                .collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(!hint_ack.body.deduplicated);

    // 3. Membership reversal: revokes ONLY derived grants without manual override, preserves pre-existing
    h.store
        .commit(vec![
            PersistenceWrite::PutMembership(
                MembershipProjection::IdentityLink(ConsentedIdentityLinkRecord {
                    scope: ctx.scope.clone(),
                    mapping_id: "map_derived".to_string(),
                    creator_id: ctx.creator_id.clone(),
                    source_provider: TargetProviderSlug::Fourthwall,
                    source_member_id: "mem_1".to_string(),
                    target_provider: TargetProviderSlug::Transistor,
                    target_destination_id: DestinationId::try_new("show_1").unwrap(),
                    consent_recorded_at: h.clock.now_iso(),
                    consent_actor_id: ctx.actor_id.clone(),
                    predated_integration: false,
                    manual_override: None,
                    revoked_at: None,
                    revision: 1,
                }),
                WriteCondition::MustNotExist,
            ),
            PersistenceWrite::PutMembership(
                MembershipProjection::IdentityLink(ConsentedIdentityLinkRecord {
                    scope: ctx.scope.clone(),
                    mapping_id: "map_override".to_string(),
                    creator_id: ctx.creator_id.clone(),
                    source_provider: TargetProviderSlug::Fourthwall,
                    source_member_id: "mem_1".to_string(),
                    target_provider: TargetProviderSlug::Transistor,
                    target_destination_id: DestinationId::try_new("show_2").unwrap(),
                    consent_recorded_at: h.clock.now_iso(),
                    consent_actor_id: ctx.actor_id.clone(),
                    predated_integration: false,
                    manual_override: Some(ManualMembershipOverride {
                        grant_active: true,
                        reason: "VIP".to_string(),
                        set_by: ctx.actor_id.clone(),
                        set_at: h.clock.now_iso(),
                    }),
                    revoked_at: None,
                    revision: 1,
                }),
                WriteCondition::MustNotExist,
            ),
        ])
        .await
        .unwrap();

    h.store.upsert_derived_grant_raw(DerivedGrantRecord {
        scope: ctx.scope.clone(),
        grant_id: "g_derived".to_string(),
        source_campaign_id: "camp_1".to_string(),
        source_member_id: "mem_1".to_string(),
        mapping_id: "map_derived".to_string(),
        test_mode: false,
        target_provider: TargetProviderSlug::Transistor,
        target_destination_id: DestinationId::try_new("show_1").unwrap(),
        remote_subscriber_id: "sub_derived".to_string(),
        active: true,
        pre_existing_subscriber: false,
        revoked_by_source_at: None,
        revision: 1,
    });
    h.store.upsert_derived_grant_raw(DerivedGrantRecord {
        scope: ctx.scope.clone(),
        grant_id: "g_preexisting".to_string(),
        source_campaign_id: "camp_1".to_string(),
        source_member_id: "mem_1".to_string(),
        mapping_id: "map_derived".to_string(),
        test_mode: false,
        target_provider: TargetProviderSlug::Transistor,
        target_destination_id: DestinationId::try_new("show_1").unwrap(),
        remote_subscriber_id: "sub_preexisting".to_string(),
        active: true,
        pre_existing_subscriber: true,
        revoked_by_source_at: None,
        revision: 1,
    });
    h.store.upsert_derived_grant_raw(DerivedGrantRecord {
        scope: ctx.scope.clone(),
        grant_id: "g_override".to_string(),
        source_campaign_id: "camp_1".to_string(),
        source_member_id: "mem_1".to_string(),
        mapping_id: "map_override".to_string(),
        test_mode: false,
        target_provider: TargetProviderSlug::Transistor,
        target_destination_id: DestinationId::try_new("show_2").unwrap(),
        remote_subscriber_id: "sub_override".to_string(),
        active: true,
        pre_existing_subscriber: false,
        revoked_by_source_at: None,
        revision: 1,
    });

    // Activation at rev 10, then out-of-order rev 9 ignored, then cancellation at rev 11
    apply_membership_reversal(
        h.store.as_ref(),
        h.clock.as_ref(),
        &ctx.scope,
        "camp_1",
        "mem_1",
        false,
        10,
        true,
        "tier_gold",
    )
    .await
    .unwrap();
    let stale_rev = apply_membership_reversal(
        h.store.as_ref(),
        h.clock.as_ref(),
        &ctx.scope,
        "camp_1",
        "mem_1",
        false,
        9,
        false,
        "tier_gold",
    )
    .await
    .unwrap();
    assert!(stale_rev.is_empty());

    let revocations = apply_membership_reversal(
        h.store.as_ref(),
        h.clock.as_ref(),
        &ctx.scope,
        "camp_1",
        "mem_1",
        false,
        11,
        false,
        "tier_gold",
    )
    .await
    .unwrap();
    assert_eq!(revocations.len(), 1);
    assert_eq!(revocations[0].remote_subscriber_id, "sub_derived");
}
