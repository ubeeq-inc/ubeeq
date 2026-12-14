mod common;

use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use ubeeq_integration_contracts::*;
use ubeeq_integration_runtime::*;

async fn setup_direct_connection(
    h: &TestHarness,
    ctx: &ActorContext,
    slug: TargetProviderSlug,
) -> ConnectionSummary {
    let cap = make_capability(ctx.scope.product_code, slug, false, false, false, false);
    h.authority.set_actor_authority(
        ctx.scope.product_code,
        ctx.scope.tenant_id.as_str(),
        ctx.actor_id.as_str(),
        slug,
        default_authority(cap.clone(), true, true),
    );
    h.authority
        .set_capabilities(ctx.scope.product_code, vec![cap]);

    let resp = h
        .service
        .create_connection(
            ctx,
            "idem_con_1",
            CreateConnectionRequest {
                provider: slug,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string(), "upload".to_string()],
                return_path: LocalReturnPath::try_new("/studio/integrations").unwrap(),
                credential_secret: Some("pk_secret_1".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(resp.status, 201);
    assert!(resp.cache_control_no_store);
    assert!(resp.location.as_deref().unwrap().contains("/connections/"));
    match resp.body {
        CreateConnectionOutcome::Verified201(s) => s,
        _ => panic!("expected Verified201"),
    }
}

#[tokio::test]
async fn suite_3_http_protocol_invariants_idempotency_if_match_and_headers() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_direct_connection(&h, &ctx, TargetProviderSlug::Vimeo).await;
    h.authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        WorkAuthoritySnapshot {
            work_id: WorkId::try_new("work_1").unwrap(),
            work_revision: NonEmptyString::try_new("1").unwrap(),
            owner_creator_id: ctx.creator_id.clone(),
            organization_id: None,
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
            age_detection_confidence: Some(0.99),
            trademark_or_deceptive_claim_signal: false,
            text_safety_flags: vec![],
            is_organization_publication: Some(false),
            organization_approval_required: Some(false),
            publication_approved_by_admin: Some(true),
            approved_work_revision: None,
            approved_digest: None,
            approved_application_id: None,
            approved_destination_id: None,
            approved_audience: None,
        },
    );

    // 1. Missing/empty Idempotency-Key -> 400
    let err = h
        .service
        .create_preview(
            &ctx,
            "   ",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap_err();
    assert_eq!(err.http_status(), 400);
    assert_eq!(err.code.as_str(), "INVALID_IDEMPOTENCY_KEY");

    // 2. Create preview with Idempotency-Key -> 201 + Location + ETag
    let op = sample_publish_op(TargetProviderSlug::Vimeo, &conn.id);
    let prv_resp = h
        .service
        .create_preview(&ctx, "idem_prv_1", op.clone())
        .await
        .unwrap();
    assert_eq!(prv_resp.status, 201);
    assert!(prv_resp.location.is_some());
    assert_eq!(prv_resp.etag.as_deref(), Some("\"rev:1\""));

    // 3. Repeat identical payload -> returns same preview without double-exec
    let prv_repeat = h
        .service
        .create_preview(&ctx, "idem_prv_1", op.clone())
        .await
        .unwrap();
    assert_eq!(prv_repeat.body.id, prv_resp.body.id);

    // 4. Repeat same Idempotency-Key with DIFFERENT payload -> 409 Conflict
    let mut different_op = sample_publish_op(TargetProviderSlug::Vimeo, &conn.id);
    if let TaggedOperationRequest::Publish(ref mut p) = different_op {
        p.notify = true;
    }
    let conflict = h
        .service
        .create_preview(&ctx, "idem_prv_1", different_op)
        .await
        .unwrap_err();
    assert_eq!(conflict.http_status(), 409);
    assert_eq!(conflict.code.as_str(), "IDEMPOTENCY_KEY_CONFLICT");

    // 5. Repeat identical Idempotency-Key AFTER actor authority revoked -> 403
    let mut revoked_auth = default_authority(
        make_capability(
            ProductCode::Ub,
            TargetProviderSlug::Vimeo,
            false,
            false,
            false,
            false,
        ),
        true,
        true,
    );
    revoked_auth.actor_allowed_manage = false;
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        revoked_auth,
    );
    let denied = h
        .service
        .create_preview(&ctx, "idem_prv_1", op)
        .await
        .unwrap_err();
    assert_eq!(denied.http_status(), 403);

    // Restore authority and test If-Match preconditions
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(
            make_capability(
                ProductCode::Ub,
                TargetProviderSlug::Vimeo,
                false,
                false,
                false,
                false,
            ),
            true,
            true,
        ),
    );
    let missing_if_match = h
        .service
        .update_connection(
            &ctx,
            &conn.id,
            "idem_upd_1",
            "",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Renamed").unwrap(),
                shared_creator_ids: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing_if_match.http_status(), 400);

    let stale_if_match = h
        .service
        .update_connection(
            &ctx,
            &conn.id,
            "idem_upd_2",
            "\"rev:99\"",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Renamed").unwrap(),
                shared_creator_ids: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale_if_match.http_status(), 409);

    let ok_upd = h
        .service
        .update_connection(
            &ctx,
            &conn.id,
            "idem_upd_3",
            "\"rev:1\"",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Renamed").unwrap(),
                shared_creator_ids: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(ok_upd.status, 200);
    assert!(ok_upd.cache_control_no_store);
    assert_eq!(ok_upd.etag.as_deref(), Some("\"rev:2\""));
}

#[tokio::test]
async fn suite_4_state_machine_leases_outbox_crash_reconcile_cancel_and_handoff() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_direct_connection(&h, &ctx, TargetProviderSlug::Vimeo).await;

    h.authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        WorkAuthoritySnapshot {
            work_id: WorkId::try_new("work_1").unwrap(),
            work_revision: NonEmptyString::try_new("1").unwrap(),
            owner_creator_id: ctx.creator_id.clone(),
            organization_id: None,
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
            age_detection_confidence: Some(0.99),
            trademark_or_deceptive_claim_signal: false,
            text_safety_flags: vec![],
            is_organization_publication: Some(false),
            organization_approval_required: Some(false),
            publication_approved_by_admin: Some(true),
            approved_work_revision: None,
            approved_digest: None,
            approved_application_id: None,
            approved_destination_id: None,
            approved_audience: None,
        },
    );

    let prv = h
        .service
        .create_preview(
            &ctx,
            "idem_p1",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;

    // 1. Crash injection BEFORE commit -> neither job nor outbox exists
    h.store.arm_crash_once(CrashPoint::BeforeCommit);
    let crashed = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_crash",
            None,
            SubmitOperationRequest {
                preview_id: prv.id.clone(),
                digest: NonEmptyString::try_new(prv.digest.clone()).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await;
    assert!(crashed.is_err());
    assert_eq!(h.store.job_count(), 0);
    assert_eq!(h.store.outbox_count(), 0);

    // 2. Normal transactional submit -> job + outbox committed before 202; outbox dispatcher recovers wakeup
    let sub = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_ok",
            None,
            SubmitOperationRequest {
                preview_id: prv.id.clone(),
                digest: NonEmptyString::try_new(prv.digest.clone()).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(sub.status, 202);
    assert!(sub.location.is_some());
    assert_eq!(h.store.job_count(), 1);
    assert_eq!(h.store.outbox_count(), 1);

    h.clock.advance_seconds(10);
    let recovered = h
        .service
        .dispatch_outbox_tick(&ctx.scope, 5, 10)
        .await
        .unwrap();
    assert_eq!(recovered, 1);

    // 3. Uncertain outcome blocks RetryJob and second execute_step; only ReconcileJob resolves
    h.mock_provider.push_execute(StepOutcome::UncertainOutcome {
        reason_code: NonEmptyString::try_new("TIMEOUT").unwrap(),
        message: "Lost ack".to_string(),
        reconciliation_hint: None,
    });
    let after_exec = h
        .service
        .process_job_tick(&ctx.scope, &sub.body.job_id, "worker_1", 60)
        .await
        .unwrap();
    assert_eq!(after_exec.state, JobState::Uncertain);
    assert_eq!(h.mock_provider.execute_calls(), 1);

    // Verify provider_idempotency_key was persisted before remote write
    let stored_job = h
        .store
        .get_job(&ctx.scope, &sub.body.job_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored_job.provider_idempotency_key.is_some());

    // Retry MUST fail with 409 UNCERTAIN_REQUIRES_RECONCILE
    let retry_err = h
        .service
        .retry_job(
            &ctx,
            &sub.body.job_id,
            "idem_retry_blocked",
            &format!("\"rev:{}\"", after_exec.revision),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(retry_err.http_status(), 409);
    assert_eq!(retry_err.code.as_str(), "UNCERTAIN_REQUIRES_RECONCILE");

    // Second execute tick MUST also refuse to run execute_step
    assert!(
        h.service
            .process_job_tick(&ctx.scope, &sub.body.job_id, "worker_2", 60)
            .await
            .is_err()
    );
    assert_eq!(h.mock_provider.execute_calls(), 1);

    // Reconcile resolves via reconcile_step (never execute_step!)
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_vimeo_1".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let reconciled = h
        .service
        .reconcile_job(
            &ctx,
            &sub.body.job_id,
            "idem_rec_1",
            &format!("\"rev:{}\"", after_exec.revision),
            None,
        )
        .await
        .unwrap();
    assert_eq!(reconciled.body.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.reconcile_calls(), 1);
    assert_eq!(h.mock_provider.execute_calls(), 1);

    // 4. Stale lease fence check on PersistenceWrite::PutJobAndLease
    let mut stale_job = h
        .store
        .get_job(&ctx.scope, &sub.body.job_id)
        .await
        .unwrap()
        .unwrap();
    stale_job.state = JobState::Failed;
    let stale_err = h
        .store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            stale_job,
            WriteCondition::ActiveLease {
                fence_token: 999,
                lease_owner: "stale_worker".to_string(),
            },
        )])
        .await
        .unwrap_err();
    assert_eq!(stale_err.http_status(), 409);

    // 5. Delivered draft succeeds as Draft only (JobState::Succeeded + RemoteState::Draft)
    let draft_op: TaggedOperationRequest = serde_json::from_value(json!({
        "schemaVersion": "1", "operation": "draft", "provider": "vimeo",
        "connectionId": conn.id.as_str(), "destinationId": "dst_1", "workId": "work_1",
        "workRevision": "1", "assets": [], "visibility": "private",
        "notify": false, "subscriberEmail": false, "metadata": {}
    }))
    .unwrap();
    let prv_draft = h
        .service
        .create_preview(&ctx, "idem_p_draft", draft_op)
        .await
        .unwrap()
        .body;
    let sub_draft = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_draft",
            None,
            SubmitOperationRequest {
                preview_id: prv_draft.id,
                digest: NonEmptyString::try_new(prv_draft.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.mock_provider
        .push_execute(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_draft_1".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Draft,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let done_draft = h
        .service
        .process_job_tick(&ctx.scope, &sub_draft.job_id, "worker_1", 60)
        .await
        .unwrap();
    assert_eq!(done_draft.state, JobState::Succeeded);
    assert_eq!(done_draft.remote_state, RemoteState::Draft);

    // 6. Handoff -> JobState::HandedOff
    let handoff_op: TaggedOperationRequest = serde_json::from_value(json!({
        "schemaVersion": "1", "operation": "handoff", "provider": "vimeo",
        "connectionId": conn.id.as_str(), "destinationId": "dst_1", "workId": "work_1",
        "workRevision": "1", "assets": [], "visibility": "private",
        "notify": false, "subscriberEmail": false, "rightsConfirmed": true, "creatorConfirmed": true
    }))
    .unwrap();
    let prv_ho = h
        .service
        .create_preview(&ctx, "idem_p_ho", handoff_op)
        .await
        .unwrap()
        .body;
    let sub_ho = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_ho",
            None,
            SubmitOperationRequest {
                preview_id: prv_ho.id,
                digest: NonEmptyString::try_new(prv_ho.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.mock_provider
        .push_execute(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "inbox_ho_1".to_string(),
                remote_version: None,
                observed_remote_state: RemoteState::Processing,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::HandedOff,
                provenance: BTreeMap::new(),
            },
        });
    let done_ho = h
        .service
        .process_job_tick(&ctx.scope, &sub_ho.job_id, "worker_1", 60)
        .await
        .unwrap();
    assert_eq!(done_ho.state, JobState::HandedOff);

    // 7. Cooperative cancel pre-dispatch -> atomic Cancelled
    let prv_c = h
        .service
        .create_preview(
            &ctx,
            "idem_p_c",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    let sub_c = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_c",
            None,
            SubmitOperationRequest {
                preview_id: prv_c.id,
                digest: NonEmptyString::try_new(prv_c.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;
    let cancelled = h
        .service
        .cancel_job(&ctx, &sub_c.job_id, "idem_cancel_1", "\"rev:1\"", None)
        .await
        .unwrap();
    assert_eq!(cancelled.body.state, JobState::Cancelled);

    // 8. Crash after persisting provider_idempotency_key before remote write -> next worker reconciles instead of double-writing!
    let prv_crash2 = h
        .service
        .create_preview(
            &ctx,
            "idem_p_crash2",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    let sub_crash2 = h
        .service
        .submit_operation(
            &ctx,
            "idem_sub_crash2",
            None,
            SubmitOperationRequest {
                preview_id: prv_crash2.id,
                digest: NonEmptyString::try_new(prv_crash2.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;

    let before_exec_count = h.mock_provider.execute_calls();
    let crash_probe = |pt: CrashPoint| {
        if pt == CrashPoint::AfterPersistIdempotencyKeyBeforeRemoteWrite {
            Err(IntegrationError::service_unavailable(
                "CRASHED_MID_STEP",
                "Simulated crash",
                RequestId::try_new("req_c").unwrap(),
            ))
        } else {
            Ok(())
        }
    };
    let wctx_crash = WorkerContext {
        registry: &h.registry,
        authority: h.authority.as_ref(),
        secrets: h.secrets.as_ref(),
        persistence: h.store.as_ref(),
        media: h.media.as_ref(),
        http: Arc::clone(&h.http) as Arc<dyn OutboundHttpPort>,
        clock: h.clock.as_ref(),
        telemetry: h.telemetry.as_ref(),
        allow_http_local_test: false,
        crash_probe: Some(&crash_probe),
    };
    assert!(
        claim_and_execute_job(&wctx_crash, &ctx.scope, &sub_crash2.job_id, "w_crash", 30)
            .await
            .is_err()
    );
    assert_eq!(h.mock_provider.execute_calls(), before_exec_count);

    // Advance past lease expiry -> next worker MUST reconcile rather than execute_step!
    h.clock.advance_seconds(35);
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_crash_rec".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let recovered_job = h
        .service
        .process_job_tick(&ctx.scope, &sub_crash2.job_id, "w_recover", 60)
        .await
        .unwrap();
    assert_eq!(recovered_job.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), before_exec_count);
}
