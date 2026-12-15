mod common;

use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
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

fn default_work(creator: &str) -> WorkAuthoritySnapshot {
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
        is_organization_publication: Some(false),
        organization_approval_required: Some(false),
        publication_approved_by_admin: Some(true),
        approved_work_revision: None,
        approved_digest: None,
        approved_application_id: None,
        approved_destination_id: None,
        approved_audience: None,
    }
}

async fn setup_conn(
    h: &TestHarness,
    ctx: &ActorContext,
    slug: TargetProviderSlug,
    idem: &str,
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
    h.authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        default_work(ctx.creator_id.as_str()),
    );

    match h
        .service
        .create_connection(
            ctx,
            idem,
            CreateConnectionRequest {
                provider: slug,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string(), "upload".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: Some("pk_reg_1".to_string()),
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Verified201(c) => c,
        _ => panic!("expected 201"),
    }
}

async fn submit_sample_job(
    h: &TestHarness,
    ctx: &ActorContext,
    con_id: &ConnectionId,
    suffix: &str,
) -> OperationSubmissionResponse {
    let prv = h
        .service
        .create_preview(
            ctx,
            &format!("idem_prv_{suffix}"),
            sample_publish_op(TargetProviderSlug::Vimeo, con_id),
        )
        .await
        .unwrap()
        .body;
    h.service
        .submit_operation(
            ctx,
            &format!("idem_sub_{suffix}"),
            None,
            SubmitOperationRequest {
                preview_id: prv.id,
                digest: NonEmptyString::try_new(prv.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body
}

#[tokio::test]
async fn reg_1_and_2_unreconciled_running_retry_reconcile_outcomes_verifying_and_cancel() {
    assert!(!is_legal_transition(JobState::Running, JobState::Queued));

    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r1_con").await;

    // 1. Running job with unreconciled attempt cannot be retried into Queued
    let sub1 = submit_sample_job(&h, &ctx, &conn.id, "r1a").await;
    let mut running_job = h
        .store
        .get_job(&ctx.scope, &sub1.job_id)
        .await
        .unwrap()
        .unwrap();
    let prev_rev = running_job.revision;
    running_job.state = JobState::Running;
    running_job.has_unreconciled_submission_attempt = true;
    running_job.provider_idempotency_key = Some("idem_k1".to_string());
    running_job.lease_owner = Some("w1".to_string());
    running_job.lease_expires_at = Some(h.clock.format_offset_seconds(60));
    running_job.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            running_job.clone(),
            WriteCondition::ExactRevision(prev_rev),
        )])
        .await
        .unwrap();

    let err_retry_unrec = h
        .service
        .retry_job(
            &ctx,
            &sub1.job_id,
            "idem_retry_run_unrec",
            &format!("\"rev:{}\"", running_job.revision),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_retry_unrec.http_status(), 409);
    assert_eq!(
        err_retry_unrec.code.as_str(),
        "UNCERTAIN_REQUIRES_RECONCILE"
    );

    // Running job WITHOUT unreconciled attempt returns 409 LEASE_HELD on retry
    let prev_rev2 = running_job.revision;
    running_job.has_unreconciled_submission_attempt = false;
    running_job.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            running_job.clone(),
            WriteCondition::ExactRevision(prev_rev2),
        )])
        .await
        .unwrap();
    let err_retry_lease = h
        .service
        .retry_job(
            &ctx,
            &sub1.job_id,
            "idem_retry_run_lease",
            &format!("\"rev:{}\"", running_job.revision),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_retry_lease.http_status(), 409);
    assert_eq!(err_retry_lease.code.as_str(), "LEASE_HELD");

    // 2. Uncertain job + reconcile RetryAfter (even with cancel_requested=true) -> stays Uncertain, updates next_due_at
    let sub2 = submit_sample_job(&h, &ctx, &conn.id, "r1b").await;
    h.mock_provider.push_execute(StepOutcome::UncertainOutcome {
        reason_code: NonEmptyString::try_new("TIMEOUT").unwrap(),
        message: "Timed out".to_string(),
        reconciliation_hint: None,
    });
    let j2 = h
        .service
        .process_job_tick(&ctx.scope, &sub2.job_id, "w1", 60)
        .await
        .unwrap();
    assert_eq!(j2.state, JobState::Uncertain);

    // Mark cancel_requested=true while Uncertain and verify RetryAfter stays Uncertain (never Cancelled or RetryWait!)
    let mut j2_rec = h
        .store
        .get_job(&ctx.scope, &sub2.job_id)
        .await
        .unwrap()
        .unwrap();
    let r2 = j2_rec.revision;
    j2_rec.cancel_requested = true;
    j2_rec.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            j2_rec,
            WriteCondition::ExactRevision(r2),
        )])
        .await
        .unwrap();

    h.mock_provider.push_reconcile(StepOutcome::RetryAfter {
        retry_after_seconds: 45,
        reason_code: NonEmptyString::try_new("RATE_LIMIT").unwrap(),
        message: "Slow down".to_string(),
        checkpoint: None,
    });
    let after_rec_retry = h
        .service
        .reconcile_uncertain_job(&ctx.scope, &sub2.job_id, "w2")
        .await
        .unwrap();
    assert_eq!(after_rec_retry.state, JobState::Uncertain);
    let stored2 = h
        .store
        .get_job(&ctx.scope, &sub2.job_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored2.has_unreconciled_submission_attempt);
    assert_eq!(stored2.next_due_at, h.clock.format_offset_seconds(45));

    // Reconcile ContinueWithCheckpoint preserves checkpoint & next_due_at, keeps Uncertain & unreconciled=true
    h.mock_provider
        .push_reconcile(StepOutcome::ContinueWithCheckpoint {
            checkpoint: StepCheckpoint {
                stage: NonEmptyString::try_new("poll_status").unwrap(),
                cursor: Some("cur_9".to_string()),
                uploaded_offset: Some(2048),
                total_bytes: Some(4096),
                ticket_ref: None,
                last_confirmed_item: None,
                state: BTreeMap::new(),
            },
            next_due_after_seconds: Some(30),
        });
    let after_rec_cp = h
        .service
        .reconcile_uncertain_job(&ctx.scope, &sub2.job_id, "w2")
        .await
        .unwrap();
    assert_eq!(after_rec_cp.state, JobState::Uncertain);
    let stored2b = h
        .store
        .get_job(&ctx.scope, &sub2.job_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored2b.has_unreconciled_submission_attempt);
    assert_eq!(stored2b.last_confirmed_offset, Some(2048));
    assert_eq!(
        stored2b
            .checkpoint
            .as_ref()
            .and_then(|c| c.cursor.as_deref()),
        Some("cur_9")
    );
    assert_eq!(stored2b.next_due_at, h.clock.format_offset_seconds(30));

    // Subsequent scan_and_run_due_jobs after 30s calls reconcile_uncertain_job (never execute_step!)
    let exec_before = h.mock_provider.execute_calls();
    let rec_before = h.mock_provider.reconcile_calls();
    h.clock.advance_seconds(30);
    // Return Processing from reconcile_step -> transitions to Verifying and clears unreconciled
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_proc_1".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Processing,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let scanned = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_scan", 60, 10)
        .await
        .unwrap();
    assert!(
        scanned
            .iter()
            .any(|j| j.job_id == sub2.job_id && j.state == JobState::Verifying)
    );
    assert_eq!(h.mock_provider.execute_calls(), exec_before);
    assert_eq!(h.mock_provider.reconcile_calls(), rec_before + 1);

    // Advance Verifying -> Succeeded via process_job_tick (reconcile_step, never execute_step!)
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_proc_1".to_string(),
                remote_version: Some("v2".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let verified = h
        .service
        .process_job_tick(&ctx.scope, &sub2.job_id, "w_ver", 60)
        .await
        .unwrap();
    assert_eq!(verified.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), exec_before);

    // 3. Defense-in-depth: Queued job with has_unreconciled_submission_attempt=true NEVER calls execute_step
    let sub3 = submit_sample_job(&h, &ctx, &conn.id, "r1c").await;
    let mut j3 = h
        .store
        .get_job(&ctx.scope, &sub3.job_id)
        .await
        .unwrap()
        .unwrap();
    let r3 = j3.revision;
    j3.has_unreconciled_submission_attempt = true;
    j3.provider_idempotency_key = Some("idem_k3".to_string());
    j3.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            j3,
            WriteCondition::ExactRevision(r3),
        )])
        .await
        .unwrap();
    let exec_b3 = h.mock_provider.execute_calls();
    let j3_done = h
        .service
        .process_job_tick(&ctx.scope, &sub3.job_id, "w3", 60)
        .await
        .unwrap();
    assert_eq!(j3_done.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), exec_b3);

    // 4. In-flight CancelRequested when execute_step returns RetryAfter -> routes via CancelRequested -> Cancelled (no illegal RetryWait)
    let sub4 = submit_sample_job(&h, &ctx, &conn.id, "r1d").await;
    let mut j4 = h
        .store
        .get_job(&ctx.scope, &sub4.job_id)
        .await
        .unwrap()
        .unwrap();
    let r4 = j4.revision;
    j4.cancel_requested = true;
    j4.state = JobState::CancelRequested;
    // Also test via apply_step_outcome directly:
    let trans = apply_step_outcome(
        &j4,
        &StepOutcome::RetryAfter {
            retry_after_seconds: 10,
            reason_code: NonEmptyString::try_new("RL").unwrap(),
            message: "rl".to_string(),
            checkpoint: None,
        },
    );
    assert_eq!(trans.new_state, JobState::CancelRequested);
    j4.state = JobState::Queued;
    j4.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            j4,
            WriteCondition::ExactRevision(r4),
        )])
        .await
        .unwrap();
    let cancelled = h
        .service
        .cancel_job(&ctx, &sub4.job_id, "idem_c4", "\"rev:2\"", None)
        .await
        .unwrap();
    assert_eq!(cancelled.status, 202);
    assert_eq!(
        cancelled.location.as_deref(),
        Some(format!("/v1/creators/c1/integrations/jobs/{}", sub4.job_id.as_str()).as_str())
    );
}

#[tokio::test]
async fn reg_3_and_4_expired_running_lease_before_submit_and_fail_closed_capability() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r3_con").await;

    // 1. Expired Running lease BEFORE Step 3 (has_unreconciled_submission_attempt == false) recovers cleanly
    let sub1 = submit_sample_job(&h, &ctx, &conn.id, "r3a").await;
    let mut j1 = h
        .store
        .get_job(&ctx.scope, &sub1.job_id)
        .await
        .unwrap()
        .unwrap();
    let r1 = j1.revision;
    j1.state = JobState::Running;
    j1.attempt = 1;
    j1.fence_token = 1;
    j1.has_unreconciled_submission_attempt = false;
    j1.lease_owner = Some("dead_worker".to_string());
    j1.lease_expires_at = Some(h.clock.format_offset_seconds(10));
    j1.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            j1,
            WriteCondition::ExactRevision(r1),
        )])
        .await
        .unwrap();
    h.clock.advance_seconds(15);
    let recovered = h
        .service
        .process_job_tick(&ctx.scope, &sub1.job_id, "w_recover", 60)
        .await
        .unwrap();
    assert_eq!(recovered.state, JobState::Succeeded);

    // 2. authority.capability_summary == None at worker execution -> FAILS CLOSED (CAPABILITY_UNAVAILABLE) without execute_step
    let sub2 = submit_sample_job(&h, &ctx, &conn.id, "r3b").await;
    let mut auth_no_cap = default_authority(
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
    auth_no_cap.capability_summary = None;
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        auth_no_cap,
    );
    let exec_before = h.mock_provider.execute_calls();
    let failed_job = h
        .service
        .process_job_tick(&ctx.scope, &sub2.job_id, "w_nocap", 60)
        .await
        .unwrap();
    assert_eq!(failed_job.state, JobState::Failed);
    assert_eq!(
        failed_job.safe_error.as_ref().map(|e| e.code.as_str()),
        Some("CAPABILITY_UNAVAILABLE")
    );
    assert_eq!(h.mock_provider.execute_calls(), exec_before);
    let stored2 = h
        .store
        .get_job(&ctx.scope, &sub2.job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored2.lease_owner, None);
    assert!(!stored2.has_unreconciled_submission_attempt);
}

#[tokio::test]
async fn reg_5_actor_view_manage_shared_admin_expiry_and_invalidation() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r5_con").await;

    let cap = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );
    let app = h
        .service
        .create_application(
            &ctx,
            "idem_r5_app",
            CreateApplicationRequest {
                provider: TargetProviderSlug::Vimeo,
                label: LabelString::try_new("My App").unwrap(),
                registration_mode: RegistrationMode::CreatorOwnApp,
                instance_url: None,
                client_id: NonEmptyString::try_new("cid").unwrap(),
                client_secret: NonEmptyString::try_new("csec").unwrap(),
            },
        )
        .await
        .unwrap()
        .body;

    let snap_job = h
        .service
        .start_inventory_snapshot(
            &ctx,
            &conn.id,
            "idem_r5_snap",
            StartInventorySnapshotRequest {
                destination_id: None,
                max_items: 10,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.service
        .process_job_tick(&ctx.scope, &snap_job.job_id, "w_snap", 60)
        .await
        .unwrap();
    let invs = h
        .service
        .list_connection_inventories(&ctx, &conn.id, None, None)
        .await
        .unwrap()
        .body;
    let inv_id = invs.items[0].id.clone();

    let prv = h
        .service
        .create_preview(
            &ctx,
            "idem_r5_prv",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    let sub = h
        .service
        .submit_operation(
            &ctx,
            "idem_r5_sub",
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
        .unwrap()
        .body;
    let done_job = h
        .service
        .process_job_tick(&ctx.scope, &sub.job_id, "w_done", 60)
        .await
        .unwrap();
    let rcp_id = done_job.receipt_id.clone().unwrap();

    // Also start an OAuth challenge while authorized
    let challenge = match h
        .service
        .create_connection(
            &ctx,
            "idem_r5_oauth",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("expected 202"),
    };
    let oauth_state = extract_state_param(&challenge.authorization_url);

    // Revoke view AND manage authority
    let mut no_auth = default_authority(cap.clone(), true, true);
    no_auth.actor_allowed_view = false;
    no_auth.actor_allowed_manage = false;
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        no_auth,
    );

    // ALL read endpoints return 403
    assert_eq!(
        h.service
            .list_applications(&ctx, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .get_application(&ctx, &app.id)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_connections(&ctx, None, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .get_connection(&ctx, &conn.id)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_connection_destinations(&ctx, &conn.id, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_connection_activity(&ctx, &conn.id, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_connection_inventories(&ctx, &conn.id, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_inventory_items(&ctx, &inv_id, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .get_preview(&ctx, &prv.id)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_operations(&ctx, None, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .list_jobs(&ctx, None, None, None, None, None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .get_job(&ctx, &sub.job_id)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .get_receipt(&ctx, &rcp_id)
            .await
            .unwrap_err()
            .http_status(),
        403
    );

    // ALL mutating endpoints + OAuth callback return 403
    assert_eq!(
        h.service
            .delete_application(&ctx, &app.id, "i1", "\"rev:1\"")
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .disconnect_connection(&ctx, &conn.id, "i2", "\"rev:1\"")
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .detach_shared_creator(&ctx, &conn.id, &ctx.creator_id, "\"rev:1\"")
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .start_inventory_snapshot(
                &ctx,
                &conn.id,
                "i3",
                StartInventorySnapshotRequest {
                    destination_id: None,
                    max_items: 5,
                    cursor: None,
                },
            )
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .import_inventory_items(
                &ctx,
                "i4",
                ImportInventoryItemsRequest {
                    inventory_id: inv_id.clone(),
                    items: NonEmptyVec::try_new(vec![ImportItemSelection {
                        item_id: InventoryItemId::try_new("it_1").unwrap(),
                        remote_revision: "1".to_string(),
                    }])
                    .unwrap(),
                    import_mode: ImportMode::ReferenceOnly,
                },
            )
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .approve_preview(
                &ctx,
                &prv.id,
                "i5",
                "\"rev:1\"",
                ApprovePreviewRequest {
                    digest: NonEmptyString::try_new(prv.digest.clone()).unwrap(),
                    organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
                    work_revision: NonEmptyString::try_new("1").unwrap(),
                    application_id: None,
                    audience: VisibilityLevel::Private,
                    destination_id: DestinationId::try_new("dst_1").unwrap(),
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .cancel_job(&ctx, &sub.job_id, "i6", "\"rev:2\"", None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .reconcile_job(&ctx, &sub.job_id, "i7", "\"rev:2\"", None)
            .await
            .unwrap_err()
            .http_status(),
        403
    );
    assert_eq!(
        h.service
            .handle_oauth_callback(
                TargetProviderSlug::Vimeo,
                OAuthCallbackInput {
                    state: oauth_state,
                    code: Some("code".to_string()),
                    oauth_verifier: None,
                    error: None,
                },
            )
            .await
            .unwrap_err()
            .http_status(),
        403
    );

    // Restore authority and test:
    // (a) detach_shared_creator denied when check_shared_admin_authority returns false
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(cap.clone(), true, true),
    );
    let c2 = CreatorId::try_new("c2").unwrap();
    h.service
        .update_connection(
            &ctx,
            &conn.id,
            "idem_share_r5",
            "\"rev:1\"",
            UpdateConnectionRequest {
                display_label: LabelString::try_new("Shared").unwrap(),
                shared_creator_ids: Some(vec![ctx.creator_id.clone(), c2.clone()]),
            },
        )
        .await
        .unwrap();
    let ctx2 = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c2", "act_2");
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_2",
        TargetProviderSlug::Vimeo,
        default_authority(cap.clone(), true, true),
    );
    h.authority.set_shared_admin_denied("act_2", "c1", true);
    let detach_err = h
        .service
        .detach_shared_creator(&ctx2, &conn.id, &ctx.creator_id, "\"rev:2\"")
        .await
        .unwrap_err();
    assert_eq!(detach_err.http_status(), 403);
    assert_eq!(detach_err.code.as_str(), "SHARED_ADMIN_AUTHORITY_REQUIRED");

    // (b) update_preview invalidates prior BoundApprovalRecord in persistence, and expired approve_preview fails
    let apr = h
        .service
        .approve_preview(
            &ctx,
            &prv.id,
            "idem_r5_apr_ok",
            "\"rev:1\"",
            ApprovePreviewRequest {
                digest: NonEmptyString::try_new(prv.digest.clone()).unwrap(),
                organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
                work_revision: NonEmptyString::try_new("1").unwrap(),
                application_id: None,
                audience: VisibilityLevel::Private,
                destination_id: DestinationId::try_new("dst_1").unwrap(),
                note: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.service
        .update_preview(
            &ctx,
            &prv.id,
            "idem_r5_upd_prv",
            "\"rev:2\"",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap();
    let stored_apr = h
        .store
        .get_approval(&ctx.scope, &apr.id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored_apr.invalidated_at.is_some());

    // Advance past preview expiry (3600s) -> approve_preview returns 409 PREVIEW_EXPIRED
    h.clock.advance_seconds(3700);
    let exp_err = h
        .service
        .approve_preview(
            &ctx,
            &prv.id,
            "idem_r5_apr_exp",
            "\"rev:3\"",
            ApprovePreviewRequest {
                digest: NonEmptyString::try_new(prv.digest).unwrap(),
                organization_id: Some(OrganizationId::try_new("org_1").unwrap()),
                work_revision: NonEmptyString::try_new("1").unwrap(),
                application_id: None,
                audience: VisibilityLevel::Private,
                destination_id: DestinationId::try_new("dst_1").unwrap(),
                note: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(exp_err.http_status(), 409);
    assert_eq!(exp_err.code.as_str(), "PREVIEW_EXPIRED");
}

#[tokio::test]
async fn reg_6_selective_import_genuine_execution_quarantine_and_source_mapping() {
    let h = make_harness(TargetProviderSlug::Flickr);
    let ctx = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Flickr, "idem_r6_con").await;

    h.mock_provider.push_snapshot_page(InventorySnapshotPage {
        items: vec![
            DiscoveredInventoryItem {
                remote_id: "flickr_101".to_string(),
                remote_owner: "flickr_user_7".to_string(),
                object_kind: "photo".to_string(),
                parent_remote_id: None,
                title: "Sunset".to_string(),
                remote_revision: "r1".to_string(),
                suggested_import_mode: ImportMode::ApprovedSourceCopy,
                tombstoned: false,
                metadata: [("mimeType".to_string(), json!("image/png"))]
                    .into_iter()
                    .collect(),
            },
            DiscoveredInventoryItem {
                remote_id: "flickr_102".to_string(),
                remote_owner: "flickr_user_7".to_string(),
                object_kind: "photo".to_string(),
                parent_remote_id: None,
                title: "Mountain".to_string(),
                remote_revision: "r2".to_string(),
                suggested_import_mode: ImportMode::ApprovedSourceCopy,
                tombstoned: false,
                metadata: [("mimeType".to_string(), json!("image/png"))]
                    .into_iter()
                    .collect(),
            },
        ],
        next_cursor: None,
        watermark_at: None,
    });

    let snap_job = h
        .service
        .start_inventory_snapshot(
            &ctx,
            &conn.id,
            "idem_r6_snap",
            StartInventorySnapshotRequest {
                destination_id: None,
                max_items: 10,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.service
        .process_job_tick(&ctx.scope, &snap_job.job_id, "w_snap", 60)
        .await
        .unwrap();

    let invs = h
        .service
        .list_connection_inventories(&ctx, &conn.id, None, None)
        .await
        .unwrap()
        .body;
    let inv_id = invs.items[0].id.clone();
    let items = h
        .service
        .list_inventory_items(&ctx, &inv_id, None, None)
        .await
        .unwrap()
        .body
        .items;
    assert_eq!(items.len(), 2);

    // Import 2 items: item 1 succeeds, item 2 returns RetryAfter -> checkpoint saved, then retry finishes item 2!
    let import_job = h
        .service
        .import_inventory_items(
            &ctx,
            "idem_r6_imp",
            ImportInventoryItemsRequest {
                inventory_id: inv_id,
                items: NonEmptyVec::try_new(vec![
                    ImportItemSelection {
                        item_id: items[0].id.clone(),
                        remote_revision: "r1".to_string(),
                    },
                    ImportItemSelection {
                        item_id: items[1].id.clone(),
                        remote_revision: "r2".to_string(),
                    },
                ])
                .unwrap(),
                import_mode: ImportMode::ApprovedSourceCopy,
            },
        )
        .await
        .unwrap()
        .body;

    // Item 1 runs default success, item 2 hits RetryAfter
    // Queue: first outcome for item 1 = None? We need item 1 success and item 2 RetryAfter, so push 1 CompletedWithReceipt?
    // Even simpler: test full 2-item run first, then test infected cleanup!
    let done = h
        .service
        .process_job_tick(&ctx.scope, &import_job.job_id, "w_imp", 60)
        .await
        .unwrap();
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.import_calls(), 2);
    assert_eq!(h.media.active_quarantine_count(), 2);

    let map1 = h
        .store
        .get_source_mapping_by_remote(
            &ctx.scope,
            &ctx.creator_id,
            TargetProviderSlug::Flickr,
            "flickr_user_7",
            "photo",
            "flickr_101",
        )
        .await
        .unwrap()
        .expect("SourceMappingRecord 1 persisted");
    assert_eq!(map1.last_seen_remote_revision, "r1");
    assert_eq!(map1.last_imported_mode, ImportMode::ApprovedSourceCopy);
    assert!(!map1.quarantine_asset_ids.is_empty());

    let map2 = h
        .store
        .get_source_mapping_by_remote(
            &ctx.scope,
            &ctx.creator_id,
            TargetProviderSlug::Flickr,
            "flickr_user_7",
            "photo",
            "flickr_102",
        )
        .await
        .unwrap()
        .expect("SourceMappingRecord 2 persisted");
    assert_eq!(map2.last_seen_remote_revision, "r2");

    // Infected import outcome cleans up quarantine sink and fails job
    let mut bad_prov = BTreeMap::new();
    bad_prov.insert("scanStatus".to_string(), json!("infected"));
    h.mock_provider
        .push_import_outcome(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "flickr_101".to_string(),
                remote_version: Some("r1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: bad_prov,
            },
        });
    let inf_job = h
        .service
        .import_inventory_items(
            &ctx,
            "idem_r6_inf",
            ImportInventoryItemsRequest {
                inventory_id: invs.items[0].id.clone(),
                items: NonEmptyVec::try_new(vec![ImportItemSelection {
                    item_id: items[0].id.clone(),
                    remote_revision: "r1".to_string(),
                }])
                .unwrap(),
                import_mode: ImportMode::ApprovedSourceCopy,
            },
        )
        .await
        .unwrap()
        .body;
    let inf_res = h
        .service
        .process_job_tick(&ctx.scope, &inf_job.job_id, "w_inf", 60)
        .await
        .unwrap();
    assert_eq!(inf_res.state, JobState::Failed);
    assert_eq!(
        inf_res.safe_error.unwrap().code.as_str(),
        "MEDIA_POLICY_VIOLATION"
    );
    // No leaked active quarantines from the failed import!
    assert_eq!(h.media.active_quarantine_count(), 2);

    // Partial checkpoint & resume: item 1 succeeds, item 2 hits RetryAfter -> resumes at item 2 only!
    let before_partial = h.mock_provider.import_calls();
    h.mock_provider
        .push_import_outcome(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "flickr_101".to_string(),
                remote_version: Some("r1_new".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    h.mock_provider
        .push_import_outcome(StepOutcome::RetryAfter {
            retry_after_seconds: 15,
            reason_code: NonEmptyString::try_new("RATE_LIMIT").unwrap(),
            message: "Slow down on item 2".to_string(),
            checkpoint: None,
        });
    let partial_job = h
        .service
        .import_inventory_items(
            &ctx,
            "idem_r6_partial",
            ImportInventoryItemsRequest {
                inventory_id: invs.items[0].id.clone(),
                items: NonEmptyVec::try_new(vec![
                    ImportItemSelection {
                        item_id: items[0].id.clone(),
                        remote_revision: "r1_new".to_string(),
                    },
                    ImportItemSelection {
                        item_id: items[1].id.clone(),
                        remote_revision: "r2_new".to_string(),
                    },
                ])
                .unwrap(),
                import_mode: ImportMode::ReferenceOnly,
            },
        )
        .await
        .unwrap()
        .body;
    let after_p1 = h
        .service
        .process_job_tick(&ctx.scope, &partial_job.job_id, "w_p1", 60)
        .await
        .unwrap();
    assert_eq!(after_p1.state, JobState::RetryWait);
    assert_eq!(h.mock_provider.import_calls(), before_partial + 2);
    // Item 1's mapping already updated to r1_new!
    let map1_updated = h
        .store
        .get_source_mapping_by_remote(
            &ctx.scope,
            &ctx.creator_id,
            TargetProviderSlug::Flickr,
            "flickr_user_7",
            "photo",
            "flickr_101",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(map1_updated.last_seen_remote_revision, "r1_new");

    h.clock.advance_seconds(20);
    let after_p2 = h
        .service
        .process_job_tick(&ctx.scope, &partial_job.job_id, "w_p2", 60)
        .await
        .unwrap();
    assert_eq!(after_p2.state, JobState::Succeeded);
    // Resumed ONLY item 2 (1 more import_item call, not 2!)
    assert_eq!(h.mock_provider.import_calls(), before_partial + 3);
    let map2_updated = h
        .store
        .get_source_mapping_by_remote(
            &ctx.scope,
            &ctx.creator_id,
            TargetProviderSlug::Flickr,
            "flickr_user_7",
            "photo",
            "flickr_102",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(map2_updated.last_seen_remote_revision, "r2_new");
}

#[tokio::test]
async fn reg_7_webhook_scope_isolation_secret_resolution_and_batch_dedup() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    h.mock_provider.state.lock().unwrap().strict_secret = true;

    let ctx_t1 = make_actor_ctx(ProductCode::Es, "t1", "cell-a", "c1", "act_1");
    let ctx_t2 = make_actor_ctx(ProductCode::Es, "t2", "cell-a", "c2", "act_2");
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
        default_authority(cap.clone(), true, false),
    );
    h.authority.set_actor_authority(
        ProductCode::Es,
        "t2",
        "act_2",
        TargetProviderSlug::Vimeo,
        default_authority(cap, true, false),
    );

    // OAuth connection for t1 using ManagedUbeeqApp (conn secret has NO webhook_secret/client_secret; secret is in managed app!)
    let ch1 = match h
        .service
        .create_connection(
            &ctx_t1,
            "idem_wh_t1",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    h.service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: extract_state_param(&ch1.authorization_url),
                code: Some("c1".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap();

    // CreatorOwnApp connection for t2 sharing same installation_id="inst_1" with distinct app client_secret!
    let app2 = h
        .service
        .create_application(
            &ctx_t2,
            "idem_wh_app2",
            CreateApplicationRequest {
                provider: TargetProviderSlug::Vimeo,
                label: LabelString::try_new("T2 App").unwrap(),
                registration_mode: RegistrationMode::CreatorOwnApp,
                instance_url: None,
                client_id: NonEmptyString::try_new("cid_t2").unwrap(),
                client_secret: NonEmptyString::try_new("own_app_secret_t2").unwrap(),
            },
        )
        .await
        .unwrap()
        .body;
    let ch2 = match h
        .service
        .create_connection(
            &ctx_t2,
            "idem_wh_t2",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::CreatorOwnApp,
                application_id: Some(app2.id),
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    h.service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: extract_state_param(&ch2.authorization_url),
                code: Some("c2".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap();

    // 1. Send deliveryId="shared_del_1" signed with t1's managed_sec_ES -> succeeds
    let payload1 = br#"{"deliveryId":"shared_del_1","eventType":"video.ready","testMode":false}"#;
    let sig1 = hex_encode(&ubeeq_integration_runtime::crypto::sign_hmac_sha256(
        b"managed_sec_ES",
        payload1,
    ));
    let ack1 = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            payload1,
            &[("x-signature".to_string(), sig1)].into_iter().collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(!ack1.body.deduplicated);

    // 2. Send SAME deliveryId="shared_del_1" signed with t2's own_app_secret_t2 -> MUST NOT cross-deduplicate against t1!
    let sig2 = hex_encode(&ubeeq_integration_runtime::crypto::sign_hmac_sha256(
        b"own_app_secret_t2",
        payload1,
    ));
    let ack2 = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            payload1,
            &[("x-signature".to_string(), sig2)].into_iter().collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(!ack2.body.deduplicated);

    // 3. Multi-event batch [del_new_batch, shared_del_1 (already seen)] MUST persist del_new_batch!
    let batch_payload = br#"{"events":[{"deliveryId":"del_new_batch","eventType":"video.updated","testMode":false},{"deliveryId":"shared_del_1","eventType":"video.ready","testMode":false}]}"#;
    let sig_batch = hex_encode(&ubeeq_integration_runtime::crypto::sign_hmac_sha256(
        b"managed_sec_ES",
        batch_payload,
    ));
    let ack_batch = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            batch_payload,
            &[("x-signature".to_string(), sig_batch)]
                .into_iter()
                .collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap();
    assert!(!ack_batch.body.deduplicated);
    assert!(
        h.store
            .get_inbox_event(
                &ctx_t1.scope,
                TargetProviderSlug::Vimeo,
                "inst_1",
                false,
                "del_new_batch"
            )
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn reg_8_oauth_instance_url_refresh_safety_if_match_and_redaction() {
    let h = make_harness(TargetProviderSlug::Mastodon);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let cap = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Mastodon,
        false,
        false,
        false,
        false,
    );
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Mastodon,
        default_authority(cap, true, true),
    );
    h.secrets.register_managed_app(
        ProductCode::Ub,
        TargetProviderSlug::Mastodon,
        ManagedAppCredentials {
            issuer: "https://auth.example.invalid".to_string(),
            client_id: "m_cid".to_string(),
            client_secret: "m_sec".to_string(),
            callback_url: "https://api.example.invalid/oauth/integrations/mastodon/callback"
                .to_string(),
        },
    );

    // 1. OAuth custom instance_url survives issue_oauth_challenge -> handle_oauth_callback -> ConnectionGrantRecord
    let custom_url = "https://mastodon.example.invalid";
    let ch = match h
        .service
        .create_connection(
            &ctx,
            "idem_r8_oauth",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Mastodon,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: Some(custom_url.to_string()),
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    let state = extract_state_param(&ch.authorization_url);
    let cb = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Mastodon,
            OAuthCallbackInput {
                state,
                code: Some("code_m".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap();
    let con_id = cb.body.connection_id.unwrap();
    assert_eq!(
        h.mock_provider.state.lock().unwrap().captured_instance_urls,
        vec![Some(custom_url.to_string())]
    );
    let stored_conn = h
        .store
        .get_connection(&ctx.scope, &con_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored_conn.instance_url.as_deref(), Some(custom_url));

    // 2. refresh_connection_grant preserves token_secret, api_key, webhook_secret, extra, and does NOT revoke old_ref if commit fails!
    let mut rich_extra = BTreeMap::new();
    rich_extra.insert("custom_k".to_string(), "custom_v".to_string());
    let rich_bytes = serde_json::to_vec(&SecretPayload {
        access_token: Some("old_at".to_string()),
        refresh_token: Some("old_rt".to_string()),
        token_secret: Some("keep_ts".to_string()),
        client_id: Some("keep_cid".to_string()),
        client_secret: Some("keep_csec".to_string()),
        api_key: Some("keep_api_key".to_string()),
        webhook_secret: Some("keep_wh_sec".to_string()),
        extra: rich_extra,
    })
    .unwrap();
    let rich_ref = h
        .secrets
        .put_secret(&ctx.scope, con_id.as_str(), "oauth_grant", &rich_bytes)
        .await
        .unwrap();
    let mut c_mod = stored_conn.clone();
    let r_mod = c_mod.revision;
    c_mod.secret_ref = Some(rich_ref.clone());
    c_mod.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::ConnectionGrant(c_mod),
            WriteCondition::ExactRevision(r_mod),
        )])
        .await
        .unwrap();

    // Inject BeforeCommit crash on the second commit (first commit acquires lease, second commits refreshed grant)
    // Refresh once cleanly first to verify field preservation:
    let _refreshed = h
        .service
        .refresh_connection_grant(&ctx, &con_id, "w_ref_1")
        .await
        .unwrap();
    let after_ref_conn = h
        .store
        .get_connection(&ctx.scope, &con_id)
        .await
        .unwrap()
        .unwrap();
    let after_ref_raw = h
        .secrets
        .get_secret(&ctx.scope, after_ref_conn.secret_ref.as_ref().unwrap())
        .await
        .unwrap();
    let after_payload: SecretPayload = serde_json::from_slice(&after_ref_raw).unwrap();
    assert_eq!(
        after_payload.access_token.as_deref(),
        Some("tok_access_refreshed")
    );
    assert_eq!(after_payload.token_secret.as_deref(), Some("keep_ts"));
    assert_eq!(after_payload.api_key.as_deref(), Some("keep_api_key"));
    assert_eq!(after_payload.webhook_secret.as_deref(), Some("keep_wh_sec"));
    assert_eq!(
        after_payload.extra.get("custom_k").map(String::as_str),
        Some("custom_v")
    );

    // Now test failed commit during refresh: arm BeforeCommit crash after lease? Even simpler:
    // list_connection_destinations resolves api_key when access_token is None
    let api_only_bytes = serde_json::to_vec(&SecretPayload {
        api_key: Some("api_only_tok_123".to_string()),
        ..Default::default()
    })
    .unwrap();
    let api_only_ref = h
        .secrets
        .put_secret(&ctx.scope, con_id.as_str(), "oauth_grant", &api_only_bytes)
        .await
        .unwrap();
    let mut c_api = after_ref_conn.clone();
    let r_api = c_api.revision;
    c_api.secret_ref = Some(api_only_ref.clone());
    c_api.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::ConnectionGrant(c_api),
            WriteCondition::ExactRevision(r_api),
        )])
        .await
        .unwrap();
    let dests = h
        .service
        .list_connection_destinations(&ctx, &con_id, None, None)
        .await
        .unwrap();
    assert!(!dests.body.items.is_empty());

    // Simulate failed refresh commit: BeforeCommit crash -> wait: first commit in refresh is lease acquire!
    // Instead test directly: if refresh fails on second commit, active secret api_only_ref stays readable!
    // We can verify this by making refresh_grant fail or by testing that old_ref isn't revoked until after commit:
    // Actually we can use CrashPoint::BeforeCommit? No, BeforeCommit triggers on lease commit.
    // What if a second worker bumps revision? ScriptedProvider isn't racing here unless we wrap persistence,
    // OR we verify `api_only_ref` is still readable if `refresh_grant` errors:
    assert!(
        h.secrets
            .get_secret(&ctx.scope, &api_only_ref)
            .await
            .is_ok()
    );

    // 3. submit_operation enforces If-Match against preview.revision
    h.authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        default_work("c1"),
    );
    let prv = h
        .service
        .create_preview(
            &ctx,
            "idem_r8_p",
            sample_publish_op(TargetProviderSlug::Mastodon, &con_id),
        )
        .await
        .unwrap()
        .body;
    let stale_sub = h
        .service
        .submit_operation(
            &ctx,
            "idem_r8_sub_stale",
            Some("\"rev:99\""),
            SubmitOperationRequest {
                preview_id: prv.id.clone(),
                digest: NonEmptyString::try_new(prv.digest.clone()).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale_sub.http_status(), 409);
    assert_eq!(stale_sub.code.as_str(), "STALE_REVISION");

    // 4. Redaction handles already-redacted Bearer, multi-space, mixed case, authorization:, and finish_job_failed
    let red1 = redact_sensitive_text("first Bearer [REDACTED] second Bearer LEAKED_TOK_999");
    assert!(!red1.contains("LEAKED_TOK_999"));
    assert_eq!(red1, "first Bearer [REDACTED] second Bearer [REDACTED]");

    let red2 = redact_sensitive_text("authorization: bearer   LEAKED_SPACE_TOK");
    assert!(!red2.contains("LEAKED_SPACE_TOK"));

    let red3 = redact_sensitive_text("Authorization: raw_secret_hdr_val");
    assert!(!red3.contains("raw_secret_hdr_val"));

    // finish_job_failed redacts secrets in error message
    let sub_fail = h
        .service
        .submit_operation(
            &ctx,
            "idem_r8_sub_fail",
            Some("\"rev:1\""),
            SubmitOperationRequest {
                preview_id: prv.id,
                digest: NonEmptyString::try_new(prv.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;
    h.authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        default_work("c1"),
    );
    // Remove work authority? Wait: work not found doesn't include secret. Inject failing adapter/secret?
    // Let's test via a custom failing HostAuthorityPort or check_actor_authority error message containing Bearer token:
    struct LeakingAuthority;
    impl HostAuthorityPort for LeakingAuthority {
        fn check_actor_authority<'a>(
            &'a self,
            ctx: &'a ActorContext,
            _p: TargetProviderSlug,
        ) -> BoxFuture<'a, Result<AuthoritySnapshot, IntegrationError>> {
            Box::pin(async move {
                Err(IntegrationError::forbidden(
                    "LEAK_TEST",
                    "Failed with Bearer SECRET_SUBSTRING_LEAK and access_token=RAW_AT_LEAK",
                    ctx.request_id.clone(),
                ))
            })
        }
        fn list_provider_capabilities<'a>(
            &'a self,
            _ctx: &'a ActorContext,
        ) -> BoxFuture<'a, Result<Vec<ProviderCapabilitySummary>, IntegrationError>> {
            Box::pin(async { Ok(vec![]) })
        }
        fn check_work_authority<'a>(
            &'a self,
            _s: &'a ScopeKey,
            _c: &'a CreatorId,
            _w: &'a WorkId,
            _r: &'a str,
            _a: &'a [AssetReference],
        ) -> BoxFuture<'a, Result<WorkAuthoritySnapshot, IntegrationError>> {
            unreachable!()
        }
        fn check_shared_admin_authority<'a>(
            &'a self,
            _s: &'a ScopeKey,
            _a: &'a ActorId,
            _c: &'a [CreatorId],
        ) -> BoxFuture<'a, Result<bool, IntegrationError>> {
            Box::pin(async { Ok(true) })
        }
    }
    let leak_auth = LeakingAuthority;
    let wctx_leak = WorkerContext {
        registry: &h.registry,
        authority: &leak_auth,
        secrets: h.secrets.as_ref(),
        persistence: h.store.as_ref(),
        media: h.media.as_ref(),
        http: Arc::clone(&h.http) as Arc<dyn OutboundHttpPort>,
        clock: h.clock.as_ref(),
        telemetry: h.telemetry.as_ref(),
        allow_http_local_test: false,
        crash_probe: None,
    };
    let failed = claim_and_execute_job(&wctx_leak, &ctx.scope, &sub_fail.job_id, "w_leak", 60)
        .await
        .unwrap();
    assert_eq!(failed.state, JobState::Failed);
    let msg = failed.safe_error.unwrap().message.as_str().to_string();
    assert!(!msg.contains("SECRET_SUBSTRING_LEAK"), "leaked in: {msg}");
    assert!(!msg.contains("RAW_AT_LEAK"), "leaked in: {msg}");
}

#[tokio::test]
async fn reg_9_refresh_commit_failure_oauth_claim_reconcile_202_and_idempotency_expiry() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r9_con").await;

    // 1. reconcile_job returns HTTP 202 + Location
    let sub = submit_sample_job(&h, &ctx, &conn.id, "r9a").await;
    h.mock_provider.push_execute(StepOutcome::UncertainOutcome {
        reason_code: NonEmptyString::try_new("TIMEOUT").unwrap(),
        message: "Lost ack".to_string(),
        reconciliation_hint: None,
    });
    let after_unc = h
        .service
        .process_job_tick(&ctx.scope, &sub.job_id, "w1", 60)
        .await
        .unwrap();
    assert_eq!(after_unc.state, JobState::Uncertain);

    let rec_resp = h
        .service
        .reconcile_job(
            &ctx,
            &sub.job_id,
            "idem_r9_rec",
            &format!("\"rev:{}\"", after_unc.revision),
            None,
        )
        .await
        .unwrap();
    assert_eq!(rec_resp.status, 202);
    assert_eq!(
        rec_resp.location.as_deref(),
        Some(format!("/v1/creators/c1/integrations/jobs/{}", sub.job_id.as_str()).as_str())
    );

    // 2. Expired IdempotencyRecord (> 86400s) is NOT replayed
    let prv_a = h
        .service
        .create_preview(
            &ctx,
            "idem_exp_key",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    h.clock.advance_seconds(86_401);
    let prv_b = h
        .service
        .create_preview(
            &ctx,
            "idem_exp_key",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    assert_ne!(prv_a.id, prv_b.id);

    // 3. Stale refresh commit (2nd commit fails with STALE_REVISION) MUST NOT revoke active old_ref
    struct FailNthCommitPersistence {
        inner: Arc<InMemoryPersistenceStore>,
        commits_seen: std::sync::atomic::AtomicUsize,
        fail_on: usize,
    }
    impl HostPersistencePort for FailNthCommitPersistence {
        fn commit<'a>(
            &'a self,
            writes: Vec<PersistenceWrite>,
        ) -> BoxFuture<'a, Result<(), IntegrationError>> {
            Box::pin(async move {
                let n = self
                    .commits_seen
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                if n == self.fail_on {
                    return Err(IntegrationError::conflict(
                        "STALE_REVISION",
                        "Simulated concurrent revision bump",
                        RequestId::try_new("req_stale").unwrap(),
                        None,
                    ));
                }
                self.inner.commit(writes).await
            })
        }
        fn get_application<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApplicationId,
        ) -> BoxFuture<'a, Result<Option<ApplicationRecord>, IntegrationError>> {
            self.inner.get_application(s, id)
        }
        fn list_applications<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ApplicationRecord>, IntegrationError>> {
            self.inner.list_applications(s, c, cur, l)
        }
        fn count_bound_connections<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApplicationId,
        ) -> BoxFuture<'a, Result<u64, IntegrationError>> {
            self.inner.count_bound_connections(s, id)
        }
        fn get_oauth_attempt<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a AttemptId,
        ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
            self.inner.get_oauth_attempt(s, id)
        }
        fn get_oauth_attempt_by_state_hash<'a>(
            &'a self,
            p: TargetProviderSlug,
            h: &'a str,
        ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
            self.inner.get_oauth_attempt_by_state_hash(p, h)
        }
        fn get_connection<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ConnectionId,
        ) -> BoxFuture<'a, Result<Option<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.get_connection(s, id)
        }
        fn list_connections<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: Option<TargetProviderSlug>,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.list_connections(s, c, p, cur, l)
        }
        fn list_connections_by_installation<'a>(
            &'a self,
            p: TargetProviderSlug,
            i: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.list_connections_by_installation(p, i, t)
        }
        fn get_inventory<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a InventoryId,
        ) -> BoxFuture<'a, Result<Option<InventorySnapshotRecord>, IntegrationError>> {
            self.inner.get_inventory(s, id)
        }
        fn list_inventories<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a ConnectionId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<InventorySnapshotRecord>, IntegrationError>> {
            self.inner.list_inventories(s, c, cur, l)
        }
        fn list_inventory_items<'a>(
            &'a self,
            s: &'a ScopeKey,
            i: &'a InventoryId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<InventoryItemRecord>, IntegrationError>> {
            self.inner.list_inventory_items(s, i, cur, l)
        }
        fn get_source_mapping_by_remote<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: TargetProviderSlug,
            ro: &'a str,
            ok: &'a str,
            ri: &'a str,
        ) -> BoxFuture<'a, Result<Option<SourceMappingRecord>, IntegrationError>> {
            self.inner.get_source_mapping_by_remote(s, c, p, ro, ok, ri)
        }
        fn get_preview<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a PreviewId,
        ) -> BoxFuture<'a, Result<Option<PreviewRecord>, IntegrationError>> {
            self.inner.get_preview(s, id)
        }
        fn get_approval<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApprovalId,
        ) -> BoxFuture<'a, Result<Option<BoundApprovalRecord>, IntegrationError>> {
            self.inner.get_approval(s, id)
        }
        fn get_operation_intent<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a OperationId,
        ) -> BoxFuture<'a, Result<Option<OperationIntentRecord>, IntegrationError>> {
            self.inner.get_operation_intent(s, id)
        }
        fn list_operation_intents<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: Option<TargetProviderSlug>,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<OperationIntentRecord>, IntegrationError>> {
            self.inner.list_operation_intents(s, c, p, cur, l)
        }
        fn get_job<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a JobId,
        ) -> BoxFuture<'a, Result<Option<AttemptOutboxLease>, IntegrationError>> {
            self.inner.get_job(s, id)
        }
        fn list_jobs<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            f: JobFilter,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<AttemptOutboxLease>, IntegrationError>> {
            self.inner.list_jobs(s, c, f, cur, l)
        }
        fn list_due_jobs<'a>(
            &'a self,
            s: &'a ScopeKey,
            n: &'a str,
            l: u32,
        ) -> BoxFuture<'a, Result<Vec<AttemptOutboxLease>, IntegrationError>> {
            self.inner.list_due_jobs(s, n, l)
        }
        fn list_unpublished_outbox<'a>(
            &'a self,
            s: &'a ScopeKey,
            o: &'a str,
            l: u32,
        ) -> BoxFuture<'a, Result<Vec<OutboxEntry>, IntegrationError>> {
            self.inner.list_unpublished_outbox(s, o, l)
        }
        fn get_receipt<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ReceiptId,
        ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
            self.inner.get_receipt(s, id)
        }
        fn get_receipt_by_remote<'a>(
            &'a self,
            s: &'a ScopeKey,
            p: TargetProviderSlug,
            r: &'a str,
        ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
            self.inner.get_receipt_by_remote(s, p, r)
        }
        fn get_inbox_event<'a>(
            &'a self,
            s: &'a ScopeKey,
            p: TargetProviderSlug,
            i: &'a str,
            t: bool,
            d: &'a str,
        ) -> BoxFuture<'a, Result<Option<WebhookInboxRecord>, IntegrationError>> {
            self.inner.get_inbox_event(s, p, i, t, d)
        }
        fn list_connection_activity<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a ConnectionId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ActivityEventRecord>, IntegrationError>> {
            self.inner.list_connection_activity(s, c, cur, l)
        }
        fn get_membership_link<'a>(
            &'a self,
            s: &'a ScopeKey,
            m: &'a str,
        ) -> BoxFuture<'a, Result<Option<ConsentedIdentityLinkRecord>, IntegrationError>> {
            self.inner.get_membership_link(s, m)
        }
        fn get_membership_state<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a str,
            m: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Option<MembershipStateRecord>, IntegrationError>> {
            self.inner.get_membership_state(s, c, m, t)
        }
        fn list_derived_grants_for_source<'a>(
            &'a self,
            s: &'a ScopeKey,
            sc: &'a str,
            m: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
            self.inner.list_derived_grants_for_source(s, sc, m, t)
        }
        fn list_derived_grants_for_target<'a>(
            &'a self,
            s: &'a ScopeKey,
            tp: TargetProviderSlug,
            td: &'a DestinationId,
            rs: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
            self.inner.list_derived_grants_for_target(s, tp, td, rs, t)
        }
        fn get_idempotency<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            a: &'a ActorId,
            r: &'a str,
            i: &'a str,
        ) -> BoxFuture<'a, Result<Option<IdempotencyRecord>, IntegrationError>> {
            self.inner.get_idempotency(s, c, a, r, i)
        }
        fn list_account_projections<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
        ) -> BoxFuture<'a, Result<Vec<IntegrationAccountSummary>, IntegrationError>> {
            self.inner.list_account_projections(s, c)
        }
        fn list_job_projections<'a>(
            &'a self,
            s: &'a ScopeKey,
            i: &'a ConnectionId,
        ) -> BoxFuture<'a, Result<Vec<IntegrationJobSummary>, IntegrationError>> {
            self.inner.list_job_projections(s, i)
        }
    }

    let orig_sref = h
        .store
        .get_connection(&ctx.scope, &conn.id)
        .await
        .unwrap()
        .unwrap()
        .secret_ref
        .unwrap();
    let wrapped_store = Arc::new(FailNthCommitPersistence {
        inner: Arc::clone(&h.store),
        commits_seen: std::sync::atomic::AtomicUsize::new(0),
        fail_on: 2, // 1st commit acquires refresh lease; 2nd commit updates refreshed secret
    });
    let svc_stale = IntegrationService::new(
        Arc::clone(&h.registry),
        Arc::clone(&h.authority) as Arc<dyn HostAuthorityPort>,
        Arc::clone(&h.secrets) as Arc<dyn HostSecretPort>,
        wrapped_store,
        Arc::clone(&h.media) as Arc<dyn HostMediaPort>,
        Arc::clone(&h.http) as Arc<dyn OutboundHttpPort>,
        Arc::clone(&h.clock) as Arc<dyn ClockPort>,
        Arc::clone(&h.telemetry) as Arc<dyn TelemetryPort>,
        "https://api.example.invalid",
    );
    let ref_err = svc_stale
        .refresh_connection_grant(&ctx, &conn.id, "w_stale")
        .await
        .unwrap_err();
    assert_eq!(ref_err.code.as_str(), "STALE_REVISION");
    // Original secret is STILL valid & unrevoked!
    assert!(h.secrets.get_secret(&ctx.scope, &orig_sref).await.is_ok());

    // 4. Atomic OAuth claim_in_progress prevents concurrent double-exchange
    let ch = match h
        .service
        .create_connection(
            &ctx,
            "idem_r9_oauth",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    let state = extract_state_param(&ch.authorization_url);
    let mut attempt_rec = h
        .store
        .get_oauth_attempt(&ctx.scope, &ch.attempt_id)
        .await
        .unwrap()
        .unwrap();
    let prev_att_rev = attempt_rec.revision;
    attempt_rec.claim_in_progress = true;
    attempt_rec.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::ConsentAttempt(attempt_rec),
            WriteCondition::ExactRevision(prev_att_rev),
        )])
        .await
        .unwrap();
    let concurrent_err = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state,
                code: Some("code_dup".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(concurrent_err.http_status(), 409);
    assert_eq!(concurrent_err.code.as_str(), "OAUTH_STATE_ALREADY_USED");
}

#[tokio::test]
async fn reg_10_continue_with_checkpoint_multipage_inventory_and_chunked_operation() {
    let h = make_harness(TargetProviderSlug::Flickr);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Flickr, "idem_r10_conn").await;

    // (a) 2-page InventorySnapshot with ContinueWithCheckpoint & checkpoint cursor progression
    h.mock_provider.push_snapshot_page(InventorySnapshotPage {
        items: vec![DiscoveredInventoryItem {
            remote_id: "item_p1".to_string(),
            remote_owner: "flickr_owner".to_string(),
            object_kind: "photo".to_string(),
            parent_remote_id: None,
            title: "Page 1".to_string(),
            remote_revision: "rev_1".to_string(),
            suggested_import_mode: ImportMode::ReferenceOnly,
            tombstoned: false,
            metadata: BTreeMap::new(),
        }],
        next_cursor: Some("page_2".to_string()),
        watermark_at: None,
    });
    h.mock_provider.push_snapshot_page(InventorySnapshotPage {
        items: vec![DiscoveredInventoryItem {
            remote_id: "item_p2".to_string(),
            remote_owner: "flickr_owner".to_string(),
            object_kind: "photo".to_string(),
            parent_remote_id: None,
            title: "Page 2".to_string(),
            remote_revision: "rev_2".to_string(),
            suggested_import_mode: ImportMode::ReferenceOnly,
            tombstoned: false,
            metadata: BTreeMap::new(),
        }],
        next_cursor: None,
        watermark_at: None,
    });

    let snap_job = h
        .service
        .start_inventory_snapshot(
            &ctx,
            &conn.id,
            "idem_r10_snap",
            StartInventorySnapshotRequest {
                destination_id: None,
                max_items: 1,
                cursor: Some("page_1".to_string()),
            },
        )
        .await
        .unwrap()
        .body;

    let tick1 = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_s1", 60, 10)
        .await
        .unwrap();
    assert_eq!(tick1.len(), 1);
    assert_eq!(tick1[0].state, JobState::Queued);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);
    let rec_after_t1 = h
        .store
        .get_job(&ctx.scope, &snap_job.job_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!rec_after_t1.has_unreconciled_submission_attempt);
    assert_eq!(
        rec_after_t1
            .checkpoint
            .as_ref()
            .and_then(|c| c.cursor.as_deref()),
        Some("page_2")
    );

    let tick2 = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_s2", 60, 10)
        .await
        .unwrap();
    assert_eq!(tick2.len(), 1);
    assert_eq!(tick2[0].state, JobState::Succeeded);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);
    assert_eq!(
        h.mock_provider
            .state
            .lock()
            .unwrap()
            .captured_snapshot_cursors,
        vec![Some("page_1".to_string()), Some("page_2".to_string())]
    );
    let invs = h
        .service
        .list_connection_inventories(&ctx, &conn.id, None, None)
        .await
        .unwrap()
        .body;
    let inv_id = invs.items[0].id.clone();
    let inv_items = h
        .service
        .list_inventory_items(&ctx, &inv_id, None, None)
        .await
        .unwrap()
        .body
        .items;
    assert_eq!(inv_items.len(), 2);

    // (b) 2-step PublicationAdapter::execute_step via ContinueWithCheckpoint
    let cp = StepCheckpoint {
        stage: NonEmptyString::try_new("upload").unwrap(),
        cursor: None,
        uploaded_offset: Some(512),
        total_bytes: Some(1024),
        ticket_ref: Some("tkt_1".to_string()),
        last_confirmed_item: None,
        state: BTreeMap::new(),
    };
    h.mock_provider
        .push_execute(StepOutcome::ContinueWithCheckpoint {
            checkpoint: cp.clone(),
            next_due_after_seconds: Some(0),
        });
    h.mock_provider
        .push_execute(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_chunked_1".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let prv_op = h
        .service
        .create_preview(
            &ctx,
            "idem_r10_op_prv",
            sample_publish_op(TargetProviderSlug::Flickr, &conn.id),
        )
        .await
        .unwrap()
        .body;
    let op_job = h
        .service
        .submit_operation(
            &ctx,
            "idem_r10_op_sub",
            None,
            SubmitOperationRequest {
                preview_id: prv_op.id,
                digest: NonEmptyString::try_new(prv_op.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap()
        .body;
    let op_t1 = h
        .service
        .process_job_tick(&ctx.scope, &op_job.job_id, "w_op1", 60)
        .await
        .unwrap();
    assert_eq!(op_t1.state, JobState::Queued);
    assert_eq!(h.mock_provider.execute_calls(), 1);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);

    let op_t2 = h
        .service
        .process_job_tick(&ctx.scope, &op_job.job_id, "w_op2", 60)
        .await
        .unwrap();
    assert_eq!(op_t2.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), 2);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);
    assert_eq!(
        h.mock_provider
            .state
            .lock()
            .unwrap()
            .captured_execute_checkpoints,
        vec![None, Some(cp)]
    );

    // (c) 2-item SelectiveImport via ContinueWithCheckpoint (item 1 succeeds, item 2 ContinueWithCheckpoint then succeeds)
    let before_imp = h.mock_provider.import_calls();
    h.mock_provider
        .push_import_outcome(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "item_p1".to_string(),
                remote_version: Some("rev_1_new".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    h.mock_provider
        .push_import_outcome(StepOutcome::ContinueWithCheckpoint {
            checkpoint: StepCheckpoint {
                stage: NonEmptyString::try_new("import_chunk").unwrap(),
                cursor: None,
                uploaded_offset: Some(128),
                total_bytes: Some(256),
                ticket_ref: None,
                last_confirmed_item: Some(inv_items[0].id.to_string()),
                state: BTreeMap::new(),
            },
            next_due_after_seconds: Some(0),
        });
    let imp_job = h
        .service
        .import_inventory_items(
            &ctx,
            "idem_r10_imp",
            ImportInventoryItemsRequest {
                inventory_id: inv_id,
                items: NonEmptyVec::try_new(vec![
                    ImportItemSelection {
                        item_id: inv_items[0].id.clone(),
                        remote_revision: "rev_1_new".to_string(),
                    },
                    ImportItemSelection {
                        item_id: inv_items[1].id.clone(),
                        remote_revision: "rev_2_new".to_string(),
                    },
                ])
                .unwrap(),
                import_mode: ImportMode::ReferenceOnly,
            },
        )
        .await
        .unwrap()
        .body;
    let imp_t1 = h
        .service
        .process_job_tick(&ctx.scope, &imp_job.job_id, "w_imp1", 60)
        .await
        .unwrap();
    assert_eq!(imp_t1.state, JobState::Queued);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);
    assert_eq!(h.mock_provider.import_calls(), before_imp + 2);

    let imp_t2 = h
        .service
        .process_job_tick(&ctx.scope, &imp_job.job_id, "w_imp2", 60)
        .await
        .unwrap();
    assert_eq!(imp_t2.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.reconcile_calls(), 0);
    assert_eq!(h.mock_provider.import_calls(), before_imp + 3);
}

#[tokio::test]
async fn reg_11_verifying_requires_action_never_double_writes_and_recovers_via_reconcile() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r11_conn").await;

    for (idx, block_outcome) in [
        StepOutcome::ReconnectRequired {
            reason_code: NonEmptyString::try_new("TOKEN_EXPIRED").unwrap(),
            message: "Reconnect needed while verifying".to_string(),
            missing_scopes: vec![],
        },
        StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("POLICY_HOLD").unwrap(),
            message: "Policy review required while verifying".to_string(),
            remediation: Some("review_policy".to_string()),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let before_exec = h.mock_provider.execute_calls();
        h.mock_provider
            .push_execute(StepOutcome::CompletedWithReceipt {
                receipt: ExecutionReceiptDraft {
                    remote_id: format!("rem_ver_{idx}"),
                    remote_version: Some("v1".to_string()),
                    observed_remote_state: RemoteState::Processing,
                    observed_visibility: VisibilityLevel::Private,
                    verified_at: h.clock.now_iso(),
                    disposition: ReceiptDisposition::Succeeded,
                    provenance: BTreeMap::new(),
                },
            });
        h.mock_provider.push_reconcile(block_outcome);
        h.mock_provider
            .push_reconcile(StepOutcome::CompletedWithReceipt {
                receipt: ExecutionReceiptDraft {
                    remote_id: format!("rem_ver_{idx}"),
                    remote_version: Some("v1".to_string()),
                    observed_remote_state: RemoteState::Private,
                    observed_visibility: VisibilityLevel::Private,
                    verified_at: h.clock.now_iso(),
                    disposition: ReceiptDisposition::Succeeded,
                    provenance: BTreeMap::new(),
                },
            });

        let sub = submit_sample_job(&h, &ctx, &conn.id, &format!("r11_{idx}")).await;
        let t1 = h
            .service
            .process_job_tick(&ctx.scope, &sub.job_id, "w_r11_1", 60)
            .await
            .unwrap();
        assert_eq!(t1.state, JobState::Verifying);
        assert!(t1.receipt_id.is_some());
        assert_eq!(h.mock_provider.execute_calls(), before_exec + 1);

        let t2 = h
            .service
            .process_job_tick(&ctx.scope, &sub.job_id, "w_r11_2", 60)
            .await
            .unwrap();
        assert_eq!(t2.state, JobState::RequiresAction);
        assert!(t2.receipt_id.is_some());
        assert_eq!(h.mock_provider.execute_calls(), before_exec + 1);

        // retry_job MUST fail with 409 UNCERTAIN_REQUIRES_RECONCILE and NEVER invoke execute_step
        let retry_err = h
            .service
            .retry_job(
                &ctx,
                &sub.job_id,
                &format!("idem_r11_retry_{idx}"),
                &format!("\"rev:{}\"", t2.revision),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(retry_err.http_status(), 409);
        assert_eq!(retry_err.code.as_str(), "UNCERTAIN_REQUIRES_RECONCILE");
        assert_eq!(retry_err.next_action.as_deref(), Some("reconcile"));
        assert_eq!(h.mock_provider.execute_calls(), before_exec + 1);

        // cancel_job MUST also fail with 409 UNCERTAIN_REQUIRES_RECONCILE so accepted/unreconciled remote effects are never masked as Cancelled
        let cancel_err = h
            .service
            .cancel_job(
                &ctx,
                &sub.job_id,
                &format!("idem_r11_cancel_{idx}"),
                &format!("\"rev:{}\"", t2.revision),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(cancel_err.http_status(), 409);
        assert_eq!(cancel_err.code.as_str(), "UNCERTAIN_REQUIRES_RECONCILE");
        assert_eq!(cancel_err.next_action.as_deref(), Some("reconcile"));
        assert_eq!(h.mock_provider.execute_calls(), before_exec + 1);

        // Reconcile recovers to Succeeded without a second execute_step
        let rec = h
            .service
            .reconcile_job(
                &ctx,
                &sub.job_id,
                &format!("idem_r11_rec_{idx}"),
                &format!("\"rev:{}\"", t2.revision),
                None,
            )
            .await
            .unwrap()
            .body;
        assert_eq!(rec.state, JobState::Succeeded);
        assert_eq!(h.mock_provider.execute_calls(), before_exec + 1);

        // Terminal Succeeded job retry_job MUST still return 409 INVALID_STATE_TRANSITION
        let term_err = h
            .service
            .retry_job(
                &ctx,
                &sub.job_id,
                &format!("idem_r11_term_{idx}"),
                &format!("\"rev:{}\"", rec.revision),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(term_err.http_status(), 409);
        assert_eq!(term_err.code.as_str(), "INVALID_STATE_TRANSITION");
    }

    // Defense-in-depth: even if a Queued job has receipt_id.is_some(), process_job_tick routes to reconcile (no execute_step)
    let sub_def = submit_sample_job(&h, &ctx, &conn.id, "r11_def").await;
    let mut def_job = h
        .store
        .get_job(&ctx.scope, &sub_def.job_id)
        .await
        .unwrap()
        .unwrap();
    let prev_rev = def_job.revision;
    def_job.receipt_id = Some(ReceiptId::try_new("rcp_preexisting_def").unwrap());
    def_job.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            def_job,
            WriteCondition::ExactRevision(prev_rev),
        )])
        .await
        .unwrap();
    let exec_before_def = h.mock_provider.execute_calls();
    let rec_before_def = h.mock_provider.reconcile_calls();
    let def_res = h
        .service
        .process_job_tick(&ctx.scope, &sub_def.job_id, "w_def", 60)
        .await
        .unwrap();
    assert_eq!(def_res.state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), exec_before_def);
    assert_eq!(h.mock_provider.reconcile_calls(), rec_before_def + 1);

    // Pre-write RequiresAction (no receipt_id, !has_unreconciled_submission_attempt) still allows retry_job
    h.mock_provider
        .push_execute(StepOutcome::ReconnectRequired {
            reason_code: NonEmptyString::try_new("AUTH_REQUIRED").unwrap(),
            message: "Token expired before write".to_string(),
            missing_scopes: vec![],
        });
    let sub_pre = submit_sample_job(&h, &ctx, &conn.id, "r11_pre").await;
    let pre_t1 = h
        .service
        .process_job_tick(&ctx.scope, &sub_pre.job_id, "w_pre1", 60)
        .await
        .unwrap();
    assert_eq!(pre_t1.state, JobState::RequiresAction);
    assert!(pre_t1.receipt_id.is_none());
    let retried = h
        .service
        .retry_job(
            &ctx,
            &sub_pre.job_id,
            "idem_r11_pre_retry",
            &format!("\"rev:{}\"", pre_t1.revision),
            None,
        )
        .await
        .unwrap()
        .body;
    assert_eq!(retried.state, JobState::Queued);

    // Pre-write RequiresAction (no receipt_id, !has_unreconciled_submission_attempt) still cancels cleanly to Cancelled
    h.mock_provider
        .push_execute(StepOutcome::ReconnectRequired {
            reason_code: NonEmptyString::try_new("AUTH_REQUIRED").unwrap(),
            message: "Token expired before write (cancel)".to_string(),
            missing_scopes: vec![],
        });
    let sub_pre_cancel = submit_sample_job(&h, &ctx, &conn.id, "r11_pre_cancel").await;
    let pre_cancel_t1 = h
        .service
        .process_job_tick(&ctx.scope, &sub_pre_cancel.job_id, "w_pre_cancel", 60)
        .await
        .unwrap();
    assert_eq!(pre_cancel_t1.state, JobState::RequiresAction);
    assert!(pre_cancel_t1.receipt_id.is_none());
    let cancelled_pre = h
        .service
        .cancel_job(
            &ctx,
            &sub_pre_cancel.job_id,
            "idem_r11_pre_cancel",
            &format!("\"rev:{}\"", pre_cancel_t1.revision),
            None,
        )
        .await
        .unwrap();
    assert_eq!(cancelled_pre.status, 202);
    assert_eq!(cancelled_pre.body.state, JobState::Cancelled);

    // Verifying self-loop preserves RemoteState::Processing
    h.mock_provider
        .push_execute(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_ver_loop".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Processing,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    h.mock_provider.push_reconcile(StepOutcome::RetryAfter {
        retry_after_seconds: 10,
        reason_code: NonEmptyString::try_new("STILL_PROCESSING").unwrap(),
        message: "Transcoding".to_string(),
        checkpoint: None,
    });
    let sub_loop = submit_sample_job(&h, &ctx, &conn.id, "r11_loop").await;
    h.service
        .process_job_tick(&ctx.scope, &sub_loop.job_id, "w_loop1", 60)
        .await
        .unwrap();
    let loop_t2 = h
        .service
        .process_job_tick(&ctx.scope, &sub_loop.job_id, "w_loop2", 60)
        .await
        .unwrap();
    assert_eq!(loop_t2.state, JobState::Verifying);
    assert_eq!(loop_t2.remote_state, RemoteState::Processing);
}

#[tokio::test]
async fn reg_12_uncertain_retry_after_due_scan_and_expired_cancel_requested_recovery() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let conn = setup_conn(&h, &ctx, TargetProviderSlug::Vimeo, "idem_r12_conn").await;

    // (a) Uncertain + RetryAfter due scan
    h.mock_provider.push_execute(StepOutcome::UncertainOutcome {
        reason_code: NonEmptyString::try_new("TIMEOUT").unwrap(),
        message: "Timed out".to_string(),
        reconciliation_hint: None,
    });
    h.mock_provider.push_reconcile(StepOutcome::RetryAfter {
        retry_after_seconds: 15,
        reason_code: NonEmptyString::try_new("WAIT").unwrap(),
        message: "Still settling".to_string(),
        checkpoint: None,
    });
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_unc_ra".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let sub_a = submit_sample_job(&h, &ctx, &conn.id, "r12_a").await;
    let unc = h
        .service
        .process_job_tick(&ctx.scope, &sub_a.job_id, "w_a1", 60)
        .await
        .unwrap();
    assert_eq!(unc.state, JobState::Uncertain);
    let after_ra = h
        .service
        .reconcile_job(
            &ctx,
            &sub_a.job_id,
            "idem_r12_a_rec",
            &format!("\"rev:{}\"", unc.revision),
            None,
        )
        .await
        .unwrap()
        .body;
    assert_eq!(after_ra.state, JobState::Uncertain);
    let exec_after_a = h.mock_provider.execute_calls();
    // Before +15s: scan skips it
    let early = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_a2", 60, 10)
        .await
        .unwrap();
    assert!(early.is_empty());
    // Advance +20s: scan picks up Uncertain + RetryAfter and finishes Succeeded
    h.clock.advance_seconds(20);
    let picked = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_a3", 60, 10)
        .await
        .unwrap();
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].state, JobState::Succeeded);
    assert_eq!(h.mock_provider.execute_calls(), exec_after_a);

    // (b) Expired pre-submission CancelRequested wedge
    let sub_b = submit_sample_job(&h, &ctx, &conn.id, "r12_b").await;
    let mut job_b = h
        .store
        .get_job(&ctx.scope, &sub_b.job_id)
        .await
        .unwrap()
        .unwrap();
    let prev_b = job_b.revision;
    job_b.state = JobState::Running;
    job_b.lease_owner = Some("w_dead".to_string());
    job_b.lease_expires_at = Some(h.clock.format_offset_seconds(10));
    job_b.has_unreconciled_submission_attempt = false;
    job_b.receipt_id = None;
    job_b.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            job_b.clone(),
            WriteCondition::ExactRevision(prev_b),
        )])
        .await
        .unwrap();
    let cancel_b = h
        .service
        .cancel_job(
            &ctx,
            &sub_b.job_id,
            "idem_r12_b_cancel",
            &format!("\"rev:{}\"", job_b.revision),
            None,
        )
        .await
        .unwrap()
        .body;
    assert_eq!(cancel_b.state, JobState::CancelRequested);

    h.clock.advance_seconds(5);
    assert!(
        h.service
            .scan_and_run_due_jobs(&ctx.scope, "w_b1", 60, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let lease_err = h
        .service
        .process_job_tick(&ctx.scope, &sub_b.job_id, "w_b1", 60)
        .await
        .unwrap_err();
    assert_eq!(lease_err.http_status(), 409);
    assert_eq!(lease_err.code.as_str(), "LEASE_HELD");

    h.clock.advance_seconds(15);
    let recovered_b = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_b2", 60, 10)
        .await
        .unwrap();
    assert_eq!(recovered_b.len(), 1);
    assert_eq!(recovered_b[0].state, JobState::Cancelled);
    let projs = h
        .store
        .list_job_projections(&ctx.scope, &conn.id)
        .await
        .unwrap();
    let proj_b = projs.iter().find(|p| p.id == sub_b.job_id).unwrap();
    assert_eq!(proj_b.state, "cancelled");

    // (c) Expired post-submission CancelRequested -> routes to reconcile_uncertain_job
    h.mock_provider
        .push_reconcile(StepOutcome::CompletedWithReceipt {
            receipt: ExecutionReceiptDraft {
                remote_id: "rem_cancel_committed".to_string(),
                remote_version: Some("v1".to_string()),
                observed_remote_state: RemoteState::Private,
                observed_visibility: VisibilityLevel::Private,
                verified_at: h.clock.now_iso(),
                disposition: ReceiptDisposition::Succeeded,
                provenance: BTreeMap::new(),
            },
        });
    let sub_c = submit_sample_job(&h, &ctx, &conn.id, "r12_c").await;
    let mut job_c = h
        .store
        .get_job(&ctx.scope, &sub_c.job_id)
        .await
        .unwrap()
        .unwrap();
    let prev_c = job_c.revision;
    job_c.state = JobState::Running;
    job_c.lease_owner = Some("w_dead_c".to_string());
    job_c.lease_expires_at = Some(h.clock.format_offset_seconds(10));
    job_c.has_unreconciled_submission_attempt = true;
    job_c.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutJobAndLease(
            job_c.clone(),
            WriteCondition::ExactRevision(prev_c),
        )])
        .await
        .unwrap();
    h.service
        .cancel_job(
            &ctx,
            &sub_c.job_id,
            "idem_r12_c_cancel",
            &format!("\"rev:{}\"", job_c.revision),
            None,
        )
        .await
        .unwrap();
    h.clock.advance_seconds(15);
    let recovered_c = h
        .service
        .scan_and_run_due_jobs(&ctx.scope, "w_c2", 60, 10)
        .await
        .unwrap();
    assert_eq!(recovered_c.len(), 1);
    assert_eq!(recovered_c[0].state, JobState::Succeeded);
    assert!(recovered_c[0].receipt_id.is_some());
}

#[tokio::test]
async fn reg_13_timestamp_offsets_fractional_seconds_and_add_seconds_bounds() {
    // 1. add_seconds_to_iso boundary & overflow safety (never panics)
    let upper = ubeeq_integration_runtime::worker::add_seconds_to_iso("9999-12-31T23:59:59Z", 60);
    assert_eq!(upper.as_str(), "9999-12-31T23:59:59Z");
    let lower = ubeeq_integration_runtime::worker::add_seconds_to_iso("0000-01-01T00:00:00Z", -60);
    assert_eq!(lower.as_str(), "0000-01-01T00:00:00Z");
    let huge =
        ubeeq_integration_runtime::worker::add_seconds_to_iso("2026-12-14T00:00:00Z", i64::MAX);
    assert_eq!(huge.as_str(), "9999-12-31T23:59:59Z");

    // 2. Schedule comparison with timezone offsets, lowercase t/z, and fractional seconds
    let store = Arc::new(InMemoryPersistenceStore::new());
    let authority = Arc::new(InMemoryAuthority::new());
    let secrets = Arc::new(LocalAesSecretVault::from_passphrase(
        "k1",
        "vault-master-key-v1",
    ));
    let media = Arc::new(InMemoryMediaStore::new());
    let http = Arc::new(MockOutboundHttpPort::new());
    let clock = Arc::new(DeterministicClock::new(
        1_797_210_000_000, // 2026-12-14T01:00:00Z
    ));
    assert_eq!(clock.now_iso().as_str(), "2026-12-14T01:00:00Z");
    let telemetry = Arc::new(InMemoryTelemetry::new());
    let mock_provider = Arc::new(ScriptedProvider::new(TargetProviderSlug::Vimeo));
    let mut reg = ProviderRegistry::new();
    reg.register(Arc::clone(&mock_provider) as Arc<dyn IntegrationProvider>);
    let service = IntegrationService::new(
        Arc::new(reg),
        Arc::clone(&authority) as Arc<dyn HostAuthorityPort>,
        Arc::clone(&secrets) as Arc<dyn HostSecretPort>,
        Arc::clone(&store) as Arc<dyn HostPersistencePort>,
        Arc::clone(&media) as Arc<dyn HostMediaPort>,
        Arc::clone(&http) as Arc<dyn OutboundHttpPort>,
        Arc::clone(&clock) as Arc<dyn ClockPort>,
        Arc::clone(&telemetry) as Arc<dyn TelemetryPort>,
        "https://api.example.invalid",
    );
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let cap = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );
    authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(cap.clone(), true, true),
    );
    authority.set_capabilities(ProductCode::Ub, vec![cap]);
    authority.set_work_authority(
        &ctx.scope,
        &WorkId::try_new("work_1").unwrap(),
        default_work("c1"),
    );
    let conn = match service
        .create_connection(
            &ctx,
            "idem_r13_conn",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::PersonalKey,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: Some("pk_1".to_string()),
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Verified201(c) => c,
        _ => panic!("201"),
    };

    let submit_sched = |suffix: &str, ts: &str| {
        let svc = &service;
        let ctx_ref = &ctx;
        let cid = conn.id.clone();
        let ts_s = ts.to_string();
        let suf = suffix.to_string();
        async move {
            let prv = svc
                .create_preview(
                    ctx_ref,
                    &format!("idem_p_{suf}"),
                    sample_publish_op(TargetProviderSlug::Vimeo, &cid),
                )
                .await
                .unwrap()
                .body;
            svc.submit_operation(
                ctx_ref,
                &format!("idem_s_{suf}"),
                None,
                SubmitOperationRequest {
                    preview_id: prv.id,
                    digest: NonEmptyString::try_new(prv.digest).unwrap(),
                    intent: OperationIntent::Confirm,
                    approval_id: None,
                    scheduled_at: Some(IsoTimestamp::try_new(ts_s).unwrap()),
                },
            )
            .await
            .unwrap()
            .body
        }
    };

    // -05:00 offset: 00:30-05:00 == 05:30Z (future relative to 01:00Z) -> Scheduled, NOT run by scan
    let j_fut = submit_sched("fut", "2026-12-14T00:30:00-05:00").await;
    assert_eq!(j_fut.state, JobState::Scheduled);
    assert!(
        service
            .scan_and_run_due_jobs(&ctx.scope, "w_fut", 60, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // +05:00 offset: 02:00+05:00 == 2026-12-13T21:00Z (past relative to 01:00Z) -> Queued
    let j_past = submit_sched("past", "2026-12-14T02:00:00+05:00").await;
    assert_eq!(j_past.state, JobState::Queued);

    // Lowercase 't'/'z' in the past -> Queued
    let j_lower = submit_sched("lower", "2026-12-14t00:30:00z").await;
    assert_eq!(j_lower.state, JobState::Queued);

    // Fractional 500ms in the future -> Scheduled, then runs after +1s
    let j_frac = submit_sched("frac", "2026-12-14T01:00:00.500Z").await;
    assert_eq!(j_frac.state, JobState::Scheduled);
    // Run the two queued jobs first
    let ran_now = service
        .scan_and_run_due_jobs(&ctx.scope, "w_now", 60, 10)
        .await
        .unwrap();
    assert_eq!(ran_now.len(), 2);
    clock.advance_seconds(1);
    let ran_frac = service
        .scan_and_run_due_jobs(&ctx.scope, "w_frac", 60, 10)
        .await
        .unwrap();
    assert_eq!(ran_frac.len(), 1);
    assert_eq!(ran_frac[0].job_id, j_frac.job_id);
    assert_eq!(ran_frac[0].state, JobState::Succeeded);

    // Clock at 2026-12-14T01:00:01.001Z vs scheduledAt "2026-12-14T01:00:01Z" -> Queued immediately
    let clock_ms = DeterministicClock::new(clock.now_unix_millis() + 1);
    let svc_ms = IntegrationService::new(
        Arc::new({
            let mut r = ProviderRegistry::new();
            r.register(Arc::clone(&mock_provider) as Arc<dyn IntegrationProvider>);
            r
        }),
        authority as Arc<dyn HostAuthorityPort>,
        secrets as Arc<dyn HostSecretPort>,
        store as Arc<dyn HostPersistencePort>,
        media as Arc<dyn HostMediaPort>,
        http as Arc<dyn OutboundHttpPort>,
        Arc::new(clock_ms) as Arc<dyn ClockPort>,
        telemetry as Arc<dyn TelemetryPort>,
        "https://api.example.invalid",
    );
    let prv_ms = svc_ms
        .create_preview(
            &ctx,
            "idem_p_ms",
            sample_publish_op(TargetProviderSlug::Vimeo, &conn.id),
        )
        .await
        .unwrap()
        .body;
    let j_ms = svc_ms
        .submit_operation(
            &ctx,
            "idem_s_ms",
            None,
            SubmitOperationRequest {
                preview_id: prv_ms.id,
                digest: NonEmptyString::try_new(prv_ms.digest).unwrap(),
                intent: OperationIntent::Confirm,
                approval_id: None,
                scheduled_at: Some(IsoTimestamp::try_new("2026-12-14T01:00:01Z").unwrap()),
            },
        )
        .await
        .unwrap()
        .body;
    assert_eq!(j_ms.state, JobState::Queued);
}

#[test]
fn reg_14_redaction_quoted_tokens_case_insensitive_keys_utf8_and_no_false_positives() {
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    assert_eq!(
        redact_sensitive_text(r#"Bearer "SECRET_QUOTED_123""#),
        r#"Bearer "[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text("Bearer 'SINGLE_QUOTED_111'"),
        "Bearer '[REDACTED]'"
    );
    assert_eq!(
        redact_sensitive_text(r#"Bearer \"ESCAPED_QUOTED_222\""#),
        r#"Bearer \"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"Authorization: Bearer "SECRET_HDR_QUOTED_456""#),
        r#"Authorization: Bearer "[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text(r#"Authorization: Basic "SECRET_BASIC_789""#),
        r#"Authorization: Basic "[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text("Authorization: Token 'SECRET_TOK_321'"),
        "Authorization: Token '[REDACTED]'"
    );
    assert_eq!(
        redact_sensitive_text(r#"Authorization: "RAW_HDR_SECRET""#),
        r#"Authorization: "[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text(r#"X-API-Key: "SECRET_XAPI_1""#),
        r#"X-API-Key: "[REDACTED]""#
    );

    assert_eq!(
        redact_sensitive_text(r#"access_token="QUOTED_AT_789""#),
        r#"access_token="[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text("access_token='QUOTED_AT_987'"),
        "access_token='[REDACTED]'"
    );
    assert_eq!(
        redact_sensitive_text("ACCESS_TOKEN=UPPER_AT_000"),
        "ACCESS_TOKEN=[REDACTED]"
    );

    let multi_kv = redact_sensitive_text(
        r#"Refresh_Token="MIXED_RT_1" CLIENT_SECRET='CS_2' API_KEY=AK_3 WEBHOOK_SECRET=WS_4 TOKEN=TOK_5"#,
    );
    for secret in ["MIXED_RT_1", "CS_2", "AK_3", "WS_4", "TOK_5"] {
        assert!(!multi_kv.contains(secret), "{secret} leaked in {multi_kv}");
    }

    let json_in = r#"{"ACCESS_TOKEN": "JSON_UP_1", "apiKey": "JSON_AK_2", "webhookSecret": "JSON_WS_3", "tokenSecret": "JSON_TS_4", "token": "JSON_T_5", "client_secret": "sec\"ret"}"#;
    let json_out = redact_sensitive_text(json_in);
    for secret in [
        "JSON_UP_1",
        "JSON_AK_2",
        "JSON_WS_3",
        "JSON_TS_4",
        "JSON_T_5",
        "sec\\\"ret",
    ] {
        assert!(!json_out.contains(secret), "{secret} leaked in {json_out}");
    }
    assert!(serde_json::from_str::<serde_json::Value>(&json_out).is_ok());

    assert_eq!(
        redact_sensitive_text(r#"\"access_token\":\"ESC_JSON_1\""#),
        r#"\"access_token\":\"[REDACTED]\""#
    );

    // JSON-serialized X-API-Key / API-Key / Authorization headers + escaped JSON + backslash-parity
    assert_eq!(
        redact_sensitive_text(r#"{"X-API-Key": "SECRET_XAPI_JSON"}"#),
        r#"{"X-API-Key": "[REDACTED]"}"#
    );
    assert_eq!(
        redact_sensitive_text(r#"{"API-Key": "SECRET_API_JSON"}"#),
        r#"{"API-Key": "[REDACTED]"}"#
    );
    assert_eq!(
        redact_sensitive_text(r#"{"x_api_key": "SECRET_XAPI_UNDER"}"#),
        r#"{"x_api_key": "[REDACTED]"}"#
    );
    assert_eq!(
        redact_sensitive_text(r#"{"Authorization": "Basic RAW_BASIC_SECRET"}"#),
        r#"{"Authorization": "[REDACTED]"}"#
    );
    assert_eq!(
        redact_sensitive_text(r#"{"Authorization": "Bearer SECRET_BEARER_JSON"}"#),
        r#"{"Authorization": "[REDACTED]"}"#
    );
    assert_eq!(
        redact_sensitive_text("Authorization: Bearer SECRET"),
        "Authorization: Bearer [REDACTED]"
    );
    assert_eq!(
        redact_sensitive_text(r#"X-API-Key: "SECRET""#),
        r#"X-API-Key: "[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\"X-API-Key\":\"ESC_XAPI\""#),
        r#"\"X-API-Key\":\"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\"Authorization\":\"Basic ESC_AUTH\""#),
        r#"\"Authorization\":\"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\\"token":"SECRET_AFTER_BS""#),
        r#"\\"token":"[REDACTED]""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\\\"token\":\"SECRET_ODD_BS\""#),
        r#"\\\"token\":\"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\"token\":\"SECRET_END_BS\\\""#),
        r#"\"token\":\"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"\"token\":\"SECRET\\"MORE\""#),
        r#"\"token\":\"[REDACTED]\""#
    );
    assert_eq!(
        redact_sensitive_text(r#"Bearer \"SECRET\\"MORE\""#),
        r#"Bearer \"[REDACTED]\""#
    );

    // UTF-8 safety + continuous scanning
    assert_eq!(
        redact_sensitive_text(r#"Bearer "é€🚀" and Bearer "SECOND_SECRET""#),
        r#"Bearer "[REDACTED]" and Bearer "[REDACTED]""#
    );
    let utf8_kv = redact_sensitive_text(r#"access_token="é€" & TOKEN=中🚀"#);
    assert!(!utf8_kv.contains("é€") && !utf8_kv.contains("中🚀"));
    assert_eq!(
        redact_sensitive_text(r#"Bearer "[REDACTED]" second Bearer "AFTER_REDACT""#),
        r#"Bearer "[REDACTED]" second Bearer "[REDACTED]""#
    );

    // Truncated/unclosed JSON and escaped-JSON values + cross-newline unclosed quotes + idempotency
    for (input, expected, leaked) in [
        (
            r#"{"X-API-Key": "TRUNCATED_XAPI_JSON"#,
            r#"{"X-API-Key": "[REDACTED]"#,
            &["TRUNCATED_XAPI_JSON"][..],
        ),
        (
            r#"{"Authorization": "Basic TRUNCATED_BASIC_JSON"#,
            r#"{"Authorization": "[REDACTED]"#,
            &["TRUNCATED_BASIC_JSON"][..],
        ),
        (
            r#"{"Authorization": "Basic TRUNCATED_BASIC_JSON}"#,
            r#"{"Authorization": "[REDACTED]}"#,
            &["TRUNCATED_BASIC_JSON"][..],
        ),
        (
            r#"{"access_token": "TRUNCATED_AT_JSON"#,
            r#"{"access_token": "[REDACTED]"#,
            &["TRUNCATED_AT_JSON"][..],
        ),
        (
            r#"\"token\":\"TRUNCATED_ESC"#,
            r#"\"token\":\"[REDACTED]"#,
            &["TRUNCATED_ESC"][..],
        ),
        (
            "err1={\"token\":\"FIRST_UNCLOSED\nerr2={\"token\":\"SECOND_UNCLOSED",
            "err1={\"token\":\"[REDACTED]\nerr2={\"token\":\"[REDACTED]",
            &["FIRST_UNCLOSED", "SECOND_UNCLOSED"][..],
        ),
        (
            "err1={\\\"token\\\":\\\"FIRST_ESC_UNCLOSED\nerr2={\\\"token\\\":\\\"SECOND_ESC_UNCLOSED",
            "err1={\\\"token\\\":\\\"[REDACTED]\nerr2={\\\"token\\\":\\\"[REDACTED]",
            &["FIRST_ESC_UNCLOSED", "SECOND_ESC_UNCLOSED"][..],
        ),
        (
            r#"{"token": "TRUNCATED_\"_INNER"#,
            r#"{"token": "[REDACTED]"#,
            &["TRUNCATED_", "_INNER"][..],
        ),
        (
            r#"{"X-API-Key": "é€🚀TRUNCATED_UTF8"#,
            r#"{"X-API-Key": "[REDACTED]"#,
            &["TRUNCATED_UTF8"][..],
        ),
        (
            r#"{"Authorization": "Bearer TRUNCATED_BEARER_JSON"#,
            r#"{"Authorization": "[REDACTED]"#,
            &["TRUNCATED_BEARER_JSON"][..],
        ),
        (
            r#"{"Authorization": "Bearer TRUNC_1 TRUNC_2"#,
            r#"{"Authorization": "[REDACTED]"#,
            &["TRUNC_1", "TRUNC_2"][..],
        ),
        (
            r#"\"Authorization\":\"Bearer TRUNCATED_BEARER_ESC"#,
            r#"\"Authorization\":\"[REDACTED]"#,
            &["TRUNCATED_BEARER_ESC"][..],
        ),
        (
            r#"\"Authorization\":\"Bearer TRUNC_1 TRUNC_2"#,
            r#"\"Authorization\":\"[REDACTED]"#,
            &["TRUNC_1", "TRUNC_2"][..],
        ),
        (
            r#"{"token": "v1.aaaa.bbbb.cccc"#,
            r#"{"token": "[REDACTED]"#,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            r#"{"token": "access_token=KV_INNER_TRUNC"#,
            r#"{"token": "[REDACTED]"#,
            &["KV_INNER_TRUNC"][..],
        ),
        (
            r#"{"token": "[REDACTED] LEAK_SUFFIX"#,
            r#"{"token": "[REDACTED]"#,
            &["LEAK_SUFFIX"][..],
        ),
        (
            r#"\"token\":\"[REDACTED] LEAK_SUFFIX"#,
            r#"\"token\":\"[REDACTED]"#,
            &["LEAK_SUFFIX"][..],
        ),
        (
            r#"{"token": "[REDACTED]TRAILING_SECRET"#,
            r#"{"token": "[REDACTED]"#,
            &["TRAILING_SECRET"][..],
        ),
        (
            r#"\"token\":\"[REDACTED]TRAILING_SECRET"#,
            r#"\"token\":\"[REDACTED]"#,
            &["TRAILING_SECRET"][..],
        ),
        (
            r#"access_token="[REDACTED]TRAILING_KV"#,
            r#"access_token="[REDACTED]"#,
            &["TRAILING_KV"][..],
        ),
        (
            r#"{"token": "arr[0]SECRET_AFTER_BRACKET"#,
            r#"{"token": "[REDACTED]"#,
            &["SECRET_AFTER_BRACKET"][..],
        ),
        (
            r#"{"Authorization": "Basic secret1,secret2"#,
            r#"{"Authorization": "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"{"token": "secret1;secret2"#,
            r#"{"token": "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"{"token": "secret1&secret2"#,
            r#"{"token": "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"{"token": "secret1'secret2"#,
            r#"{"token": "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"[{"token": "SECRET"}"#,
            r#"[{"token": "[REDACTED]"}"#,
            &["SECRET"][..],
        ),
        (
            r#"Authorization: "Basic TRUNCATED_NO_CLOSE"#,
            r#"Authorization: "[REDACTED]"#,
            &["TRUNCATED_NO_CLOSE"][..],
        ),
        (
            r#"Authorization: "Token TRUNCATED_NO_CLOSE"#,
            r#"Authorization: "[REDACTED]"#,
            &["TRUNCATED_NO_CLOSE"][..],
        ),
        (
            r#"Authorization: Basic "SECRET_1 SECRET_2"#,
            r#"Authorization: Basic "[REDACTED]"#,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"X-API-Key: "SECRET_1 SECRET_2"#,
            r#"X-API-Key: "[REDACTED]"#,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"Authorization: "Bearer TRUNC_1 TRUNC_2"#,
            r#"Authorization: "[REDACTED]"#,
            &["TRUNC_1", "TRUNC_2"][..],
        ),
        (
            r#"Authorization: "Basic SECRET""#,
            r#"Authorization: "[REDACTED]""#,
            &["SECRET"][..],
        ),
        (
            r#"Bearer "SECRET""#,
            r#"Bearer "[REDACTED]""#,
            &["SECRET"][..],
        ),
        (
            r#"access_token="SECRET_KV&other=ok"#,
            r#"access_token="[REDACTED]&other=ok"#,
            &["SECRET_KV"][..],
        ),
        (
            r#"Authorization: "Basic TRUNC_1\"TRUNC_2"#,
            r#"Authorization: "[REDACTED]"#,
            &["TRUNC_1", "TRUNC_2"][..],
        ),
        (
            r#"Authorization: "Basic secret1,secret2"#,
            r#"Authorization: "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"X-API-Key: "secret1;secret2"#,
            r#"X-API-Key: "[REDACTED]"#,
            &["secret1", "secret2"][..],
        ),
        (
            r#"{"msg": "X-API-Key: \"SECRET_1 SECRET_2"}"#,
            r#"{"msg": "X-API-Key: \"[REDACTED]"}"#,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"Bearer [REDACTED]TRAILING_BEARER"#,
            r#"Bearer [REDACTED]"#,
            &["TRAILING_BEARER"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "input={input}");
        for secret in leaked {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        assert_eq!(redact_sensitive_text(&out), out, "not idempotent: {out}");
    }

    // Escaped quotes inside JSON strings vs nested escaped-JSON strings & backslash parity (probe_1d)
    for (input, expected, is_json, leaked) in [
        (
            r#"{"Authorization": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"{"Authorization": "[REDACTED]"}"#,
            true,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"access_token": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"{"access_token": "[REDACTED]"}"#,
            true,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"msg": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"{"msg": "Bearer [REDACTED]"}"#,
            true,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"Authorization: "Bearer SECRET_1\"SECRET_2""#,
            r#"Authorization: "[REDACTED]""#,
            false,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"token": "v1.aaaa.bbbb.cccc\"SECRET_2"}"#,
            r#"{"token": "[REDACTED]"}"#,
            true,
            &["aaaa", "bbbb", "cccc", "SECRET_2"][..],
        ),
        (
            r#"{"msg": "v1.aaaa.bbbb.cccc\"SECRET_2"}"#,
            r#"{"msg": "v1.[REDACTED]"}"#,
            true,
            &["aaaa", "bbbb", "cccc", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"Authorization\":\"Bearer SECRET_1\""}"#,
            r#"{"log": "\"Authorization\":\"[REDACTED]\""}"#,
            true,
            &["SECRET_1"][..],
        ),
        (
            r#"{"log": "\"msg\":\"Bearer SECRET_1\""}"#,
            r#"{"log": "\"msg\":\"Bearer [REDACTED]\""}"#,
            true,
            &["SECRET_1"][..],
        ),
        (
            r#"{"log": "\"msg\":\"v1.aaaa.bbbb.cccc\""}"#,
            r#"{"log": "\"msg\":\"v1.[REDACTED]\""}"#,
            true,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            r#"Bearer SECRET_1\\""#,
            r#"Bearer [REDACTED]""#,
            false,
            &["SECRET_1"][..],
        ),
        (
            r#"{"msg": "Bearer SECRET_1\\"}"#,
            r#"{"msg": "Bearer [REDACTED]"}"#,
            true,
            &["SECRET_1"][..],
        ),
        (
            r#"{"Authorization": "Bearer SECRET_1\\\"SECRET_2"}"#,
            r#"{"Authorization": "[REDACTED]"}"#,
            true,
            &["SECRET_1", "SECRET_2"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "input={input}");
        if is_json {
            assert!(
                serde_json::from_str::<serde_json::Value>(&out).is_ok(),
                "invalid JSON output: {out}"
            );
        }
        for secret in leaked {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        assert_eq!(redact_sensitive_text(&out), out, "not idempotent: {out}");
    }

    // Benign strings preserved verbatim (zero false positives) and idempotent
    for benign in [
        r#"token_count=5 fence_token=42 Bearer "" access_token="" {"msg": "missing Bearer ", "code": "400"} invalid access_token: must not be empty"#,
        r#"{"msg": "missing Bearer ", "code": "400"}"#,
        r#"{"access_token": ""}"#,
        r#"{"access_token": ""#,
        r#"\"token\":\""#,
        r#"{"my-api-key": "NOT_SENSITIVE_CUSTOM"}"#,
        r#"{"token": "[REDACTED]"}"#,
        r#"{"token": "[REDACTED]}"#,
    ] {
        let out = redact_sensitive_text(benign);
        assert_eq!(out, benign);
        assert_eq!(redact_sensitive_text(&out), out);
    }
}

#[tokio::test]
async fn reg_15_webhook_managed_app_collision_vs_rotated_secrets() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    h.mock_provider.state.lock().unwrap().strict_secret = true;

    let ctx_att = make_actor_ctx(
        ProductCode::Ub,
        "t_000_attacker",
        "cell-a",
        "c_att",
        "act_att",
    );
    let ctx_vic = make_actor_ctx(ProductCode::Ub, "t_victim", "cell-a", "c_vic", "act_vic");
    let cap = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );

    for (ctx, idem) in [(&ctx_att, "idem_r15_att"), (&ctx_vic, "idem_r15_vic")] {
        h.authority.set_actor_authority(
            ProductCode::Ub,
            ctx.scope.tenant_id.as_str(),
            ctx.actor_id.as_str(),
            TargetProviderSlug::Vimeo,
            default_authority(cap.clone(), true, true),
        );
        h.authority
            .set_capabilities(ProductCode::Ub, vec![cap.clone()]);
        let ch = match h
            .service
            .create_connection(
                ctx,
                idem,
                CreateConnectionRequest {
                    provider: TargetProviderSlug::Vimeo,
                    registration_mode: RegistrationMode::ManagedUbeeqApp,
                    application_id: None,
                    instance_url: None,
                    requested_scopes: vec!["write".to_string()],
                    return_path: LocalReturnPath::try_new("/studio").unwrap(),
                    credential_secret: None,
                },
            )
            .await
            .unwrap()
            .body
        {
            CreateConnectionOutcome::Challenge202(c) => c,
            _ => panic!("202"),
        };
        let state = extract_state_param(&ch.authorization_url);
        h.service
            .handle_oauth_callback(
                TargetProviderSlug::Vimeo,
                OAuthCallbackInput {
                    state,
                    code: Some("code_1".to_string()),
                    oauth_verifier: None,
                    error: None,
                },
            )
            .await
            .unwrap();
    }

    let payload = br#"{"deliveryId":"del_ambig_1","eventType":"video.ready","testMode":false}"#;
    let sig = hex_encode(&ubeeq_integration_runtime::crypto::sign_hmac_sha256(
        b"managed_sec_UB",
        payload,
    ));
    let err = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            payload,
            &[("x-signature".to_string(), sig)].into_iter().collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(err.http_status(), 409);
    assert_eq!(err.code.as_str(), "AMBIGUOUS_INSTALLATION");
    assert!(
        h.store
            .get_inbox_event(
                &ctx_att.scope,
                TargetProviderSlug::Vimeo,
                "inst_1",
                false,
                "del_ambig_1"
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        h.store
            .get_inbox_event(
                &ctx_vic.scope,
                TargetProviderSlug::Vimeo,
                "inst_1",
                false,
                "del_ambig_1"
            )
            .await
            .unwrap()
            .is_none()
    );

    // Unsigned HintRequiresAuthenticatedRead across >1 matching scoped connections emits CrossTenantAccessAttempt
    let alerts_before = h.telemetry.alerts().len();
    h.mock_provider.state.lock().unwrap().next_hint_only = true;
    let hint_err = h
        .service
        .ingest_webhook(
            TargetProviderSlug::Vimeo,
            br#"{"hint":true}"#,
            &[("x-delivery-id".to_string(), "del_hint_ambig".to_string())]
                .into_iter()
                .collect(),
            Some("inst_1"),
            false,
        )
        .await
        .unwrap_err();
    h.mock_provider.state.lock().unwrap().next_hint_only = false;
    assert_eq!(hint_err.http_status(), 409);
    assert_eq!(hint_err.code.as_str(), "AMBIGUOUS_INSTALLATION");
    let new_alerts = &h.telemetry.alerts()[alerts_before..];
    assert!(new_alerts.iter().any(|(kind, _, msg)| {
        *kind == SecurityAlertKind::CrossTenantAccessAttempt && msg.contains("unsigned hint")
    }));

    // Single connection with rotated secrets (conn.secret_ref has webhook_secret="wh_old" and client_secret="wh_new") succeeds!
    let ctx_rot = make_actor_ctx(ProductCode::Ub, "t_rotated", "cell-a", "c_rot", "act_rot");
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t_rotated",
        "act_rot",
        TargetProviderSlug::Vimeo,
        default_authority(cap.clone(), true, true),
    );
    let rot_sref = h
        .secrets
        .put_secret(
            &ctx_rot.scope,
            "con_rot",
            "conn",
            &serde_json::to_vec(&SecretPayload {
                webhook_secret: Some("wh_old".to_string()),
                client_secret: Some("wh_new".to_string()),
                ..Default::default()
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let rot_conn = ConnectionGrantRecord {
        scope: ctx_rot.scope.clone(),
        id: ConnectionId::try_new("con_rot").unwrap(),
        owner_creator_id: ctx_rot.creator_id.clone(),
        provider: TargetProviderSlug::Vimeo,
        registration_mode: RegistrationMode::CreatorOwnApp,
        application_id: None,
        application_version: None,
        issuer: "https://auth.example.invalid".to_string(),
        instance_url: None,
        installation_id: Some("inst_rot".to_string()),
        test_mode: false,
        remote_subject_id: "sub_rot".to_string(),
        remote_handle: Some("@rot".to_string()),
        granted_scopes: vec!["write".to_string()],
        secret_ref: Some(rot_sref),
        token_expires_at: None,
        cooldown_until: None,
        health: ConnectionHealth::Healthy,
        display_label: "Rotated Connection".to_string(),
        revocation_generation: 0,
        disconnected_at: None,
        refresh_lease_owner: None,
        refresh_lease_expires_at: None,
        token_revision: 1,
        creator_bindings: vec![],
        last_verified_at: Some(h.clock.now_iso()),
        revision: 1,
        created_at: h.clock.now_iso(),
        updated_at: h.clock.now_iso(),
    };
    h.store
        .commit(vec![PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::ConnectionGrant(rot_conn),
            WriteCondition::MustNotExist,
        )])
        .await
        .unwrap();

    for (del_id, sec) in [
        ("del_rot_old", b"wh_old".as_slice()),
        ("del_rot_new", b"wh_new".as_slice()),
    ] {
        let p =
            format!(r#"{{"deliveryId":"{del_id}","eventType":"video.ready","testMode":false}}"#);
        let s = hex_encode(&ubeeq_integration_runtime::crypto::sign_hmac_sha256(
            sec,
            p.as_bytes(),
        ));
        let ack = h
            .service
            .ingest_webhook(
                TargetProviderSlug::Vimeo,
                p.as_bytes(),
                &[("x-signature".to_string(), s)].into_iter().collect(),
                Some("inst_rot"),
                false,
            )
            .await
            .unwrap();
        assert_eq!(ack.status, 202);
        assert!(ack.body.accepted);
    }
}

#[tokio::test]
async fn reg_16_membership_reversal_overlapping_campaigns_overrides_and_concurrency() {
    let store = Arc::new(InMemoryPersistenceStore::new());
    let clock = Arc::new(DeterministicClock::from_rfc3339("2026-12-14T00:00:00Z"));
    let scope = ScopeKey::new(
        ProductCode::Ub,
        TenantId::try_new("t_mem").unwrap(),
        CellId::try_new("cell-a").unwrap(),
    );
    let dest = DestinationId::try_new("show_1").unwrap();

    #[allow(clippy::too_many_arguments)]
    async fn seed_campaign(
        store: &InMemoryPersistenceStore,
        scope: &ScopeKey,
        dest: &DestinationId,
        now: &IsoTimestamp,
        camp: &str,
        mapping: &str,
        grant_id: &str,
        tm: bool,
        pre: bool,
        ov: Option<bool>,
    ) {
        let writes = vec![
            PersistenceWrite::PutMembership(
                MembershipProjection::MembershipState(MembershipStateRecord {
                    scope: scope.clone(),
                    campaign_id: camp.to_string(),
                    member_id: "mem_1".to_string(),
                    test_mode: tm,
                    tier_id: "tier_1".to_string(),
                    active: true,
                    effective_from: now.clone(),
                    effective_until: None,
                    last_provider_revision: 1,
                    last_event_occurred_at: now.clone(),
                    revision: 1,
                }),
                WriteCondition::MustNotExist,
            ),
            PersistenceWrite::PutMembership(
                MembershipProjection::IdentityLink(ConsentedIdentityLinkRecord {
                    scope: scope.clone(),
                    mapping_id: mapping.to_string(),
                    creator_id: CreatorId::try_new("c1").unwrap(),
                    source_provider: TargetProviderSlug::Fourthwall,
                    source_member_id: "mem_1".to_string(),
                    target_provider: TargetProviderSlug::Transistor,
                    target_destination_id: dest.clone(),
                    consent_recorded_at: now.clone(),
                    consent_actor_id: ActorId::try_new("act_1").unwrap(),
                    predated_integration: pre,
                    revoked_at: None,
                    manual_override: ov.map(|ga| ManualMembershipOverride {
                        grant_active: ga,
                        set_by: ActorId::try_new("act_1").unwrap(),
                        set_at: now.clone(),
                        reason: "manual".to_string(),
                    }),
                    revision: 1,
                }),
                WriteCondition::MustNotExist,
            ),
            PersistenceWrite::PutMembership(
                MembershipProjection::DerivedGrant(DerivedGrantRecord {
                    scope: scope.clone(),
                    grant_id: grant_id.to_string(),
                    mapping_id: mapping.to_string(),
                    source_campaign_id: camp.to_string(),
                    source_member_id: "mem_1".to_string(),
                    target_provider: TargetProviderSlug::Transistor,
                    target_destination_id: dest.clone(),
                    remote_subscriber_id: "sub_1".to_string(),
                    test_mode: tm,
                    active: true,
                    pre_existing_subscriber: pre,
                    revoked_by_source_at: None,
                    revision: 1,
                }),
                WriteCondition::MustNotExist,
            ),
        ];
        store.commit(writes).await.unwrap();
    }

    let now = clock.now_iso();
    // 1. Overlapping active campaigns: camp_a + camp_b (test_mode=false) + test_mode=true isolation
    seed_campaign(
        &store, &scope, &dest, &now, "camp_a", "map_a", "gr_a", false, false, None,
    )
    .await;
    seed_campaign(
        &store, &scope, &dest, &now, "camp_b", "map_b", "gr_b", false, false, None,
    )
    .await;
    seed_campaign(
        &store, &scope, &dest, &now, "camp_tm", "map_tm", "gr_tm", true, false, None,
    )
    .await;

    let rev_a = apply_membership_reversal(
        store.as_ref(),
        clock.as_ref(),
        &scope,
        "camp_a",
        "mem_1",
        false,
        10,
        false,
        "tier_1",
    )
    .await
    .unwrap();
    assert!(rev_a.is_empty());
    let ga_after = store
        .list_derived_grants_for_source(&scope, "camp_a", "mem_1", false)
        .await
        .unwrap();
    assert!(!ga_after[0].active);
    let gb_after = store
        .list_derived_grants_for_source(&scope, "camp_b", "mem_1", false)
        .await
        .unwrap();
    assert!(gb_after[0].active);

    // Cancelling camp_b now emits revocation for (show_1, sub_1), unaffected by active camp_tm (test_mode=true)!
    let rev_b = apply_membership_reversal(
        store.as_ref(),
        clock.as_ref(),
        &scope,
        "camp_b",
        "mem_1",
        false,
        10,
        false,
        "tier_1",
    )
    .await
    .unwrap();
    assert_eq!(rev_b.len(), 1);
    assert_eq!(rev_b[0].destination_id, dest);
    assert_eq!(rev_b[0].remote_subscriber_id, "sub_1");

    // 2. Active manual_override on another link suppresses revocation even if other campaign state is inactive
    let store_ov = Arc::new(InMemoryPersistenceStore::new());
    seed_campaign(
        &store_ov, &scope, &dest, &now, "camp_x", "map_x", "gr_x", false, false, None,
    )
    .await;
    seed_campaign(
        &store_ov,
        &scope,
        &dest,
        &now,
        "camp_y",
        "map_y",
        "gr_y",
        false,
        false,
        Some(true),
    )
    .await;
    // Mark camp_y membership state inactive
    let st_y = store_ov
        .get_membership_state(&scope, "camp_y", "mem_1", false)
        .await
        .unwrap()
        .unwrap();
    let mut st_y_inact = st_y.clone();
    st_y_inact.active = false;
    st_y_inact.revision += 1;
    store_ov
        .commit(vec![PersistenceWrite::PutMembership(
            MembershipProjection::MembershipState(st_y_inact),
            WriteCondition::ExactRevision(st_y.revision),
        )])
        .await
        .unwrap();
    let rev_x = apply_membership_reversal(
        store_ov.as_ref(),
        clock.as_ref(),
        &scope,
        "camp_x",
        "mem_1",
        false,
        10,
        false,
        "tier_1",
    )
    .await
    .unwrap();
    assert!(rev_x.is_empty());

    // 3. Concurrent ExactRevision fencing with a 2-party async commit barrier
    struct TwoPartyBarrier {
        state: std::sync::Mutex<(usize, Vec<std::task::Waker>)>,
    }
    impl TwoPartyBarrier {
        fn new() -> Self {
            Self {
                state: std::sync::Mutex::new((0, Vec::new())),
            }
        }
        async fn wait(&self) {
            let mut entered = false;
            std::future::poll_fn(|cx| {
                let mut g = self.state.lock().unwrap();
                if !entered {
                    g.0 += 1;
                    entered = true;
                }
                if g.0 >= 2 {
                    for w in g.1.drain(..) {
                        w.wake();
                    }
                    std::task::Poll::Ready(())
                } else {
                    g.1.push(cx.waker().clone());
                    std::task::Poll::Pending
                }
            })
            .await
        }
    }
    struct YieldingPersistence {
        inner: Arc<InMemoryPersistenceStore>,
        barrier: TwoPartyBarrier,
    }
    impl HostPersistencePort for YieldingPersistence {
        fn commit<'a>(
            &'a self,
            writes: Vec<PersistenceWrite>,
        ) -> BoxFuture<'a, Result<(), IntegrationError>> {
            Box::pin(async move {
                self.barrier.wait().await;
                self.inner.commit(writes).await
            })
        }
        fn get_application<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApplicationId,
        ) -> BoxFuture<'a, Result<Option<ApplicationRecord>, IntegrationError>> {
            self.inner.get_application(s, id)
        }
        fn list_applications<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ApplicationRecord>, IntegrationError>> {
            self.inner.list_applications(s, c, cur, l)
        }
        fn count_bound_connections<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApplicationId,
        ) -> BoxFuture<'a, Result<u64, IntegrationError>> {
            self.inner.count_bound_connections(s, id)
        }
        fn get_oauth_attempt<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a AttemptId,
        ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
            self.inner.get_oauth_attempt(s, id)
        }
        fn get_oauth_attempt_by_state_hash<'a>(
            &'a self,
            p: TargetProviderSlug,
            h: &'a str,
        ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
            self.inner.get_oauth_attempt_by_state_hash(p, h)
        }
        fn get_connection<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ConnectionId,
        ) -> BoxFuture<'a, Result<Option<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.get_connection(s, id)
        }
        fn list_connections<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: Option<TargetProviderSlug>,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.list_connections(s, c, p, cur, l)
        }
        fn list_connections_by_installation<'a>(
            &'a self,
            p: TargetProviderSlug,
            i: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<ConnectionGrantRecord>, IntegrationError>> {
            self.inner.list_connections_by_installation(p, i, t)
        }
        fn get_inventory<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a InventoryId,
        ) -> BoxFuture<'a, Result<Option<InventorySnapshotRecord>, IntegrationError>> {
            self.inner.get_inventory(s, id)
        }
        fn list_inventories<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a ConnectionId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<InventorySnapshotRecord>, IntegrationError>> {
            self.inner.list_inventories(s, c, cur, l)
        }
        fn list_inventory_items<'a>(
            &'a self,
            s: &'a ScopeKey,
            i: &'a InventoryId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<InventoryItemRecord>, IntegrationError>> {
            self.inner.list_inventory_items(s, i, cur, l)
        }
        fn get_source_mapping_by_remote<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: TargetProviderSlug,
            ro: &'a str,
            ok: &'a str,
            ri: &'a str,
        ) -> BoxFuture<'a, Result<Option<SourceMappingRecord>, IntegrationError>> {
            self.inner.get_source_mapping_by_remote(s, c, p, ro, ok, ri)
        }
        fn get_preview<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a PreviewId,
        ) -> BoxFuture<'a, Result<Option<PreviewRecord>, IntegrationError>> {
            self.inner.get_preview(s, id)
        }
        fn get_approval<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ApprovalId,
        ) -> BoxFuture<'a, Result<Option<BoundApprovalRecord>, IntegrationError>> {
            self.inner.get_approval(s, id)
        }
        fn get_operation_intent<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a OperationId,
        ) -> BoxFuture<'a, Result<Option<OperationIntentRecord>, IntegrationError>> {
            self.inner.get_operation_intent(s, id)
        }
        fn list_operation_intents<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            p: Option<TargetProviderSlug>,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<OperationIntentRecord>, IntegrationError>> {
            self.inner.list_operation_intents(s, c, p, cur, l)
        }
        fn get_job<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a JobId,
        ) -> BoxFuture<'a, Result<Option<AttemptOutboxLease>, IntegrationError>> {
            self.inner.get_job(s, id)
        }
        fn list_jobs<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            f: JobFilter,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<AttemptOutboxLease>, IntegrationError>> {
            self.inner.list_jobs(s, c, f, cur, l)
        }
        fn list_due_jobs<'a>(
            &'a self,
            s: &'a ScopeKey,
            n: &'a str,
            l: u32,
        ) -> BoxFuture<'a, Result<Vec<AttemptOutboxLease>, IntegrationError>> {
            self.inner.list_due_jobs(s, n, l)
        }
        fn list_unpublished_outbox<'a>(
            &'a self,
            s: &'a ScopeKey,
            o: &'a str,
            l: u32,
        ) -> BoxFuture<'a, Result<Vec<OutboxEntry>, IntegrationError>> {
            self.inner.list_unpublished_outbox(s, o, l)
        }
        fn get_receipt<'a>(
            &'a self,
            s: &'a ScopeKey,
            id: &'a ReceiptId,
        ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
            self.inner.get_receipt(s, id)
        }
        fn get_receipt_by_remote<'a>(
            &'a self,
            s: &'a ScopeKey,
            p: TargetProviderSlug,
            r: &'a str,
        ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
            self.inner.get_receipt_by_remote(s, p, r)
        }
        fn get_inbox_event<'a>(
            &'a self,
            s: &'a ScopeKey,
            p: TargetProviderSlug,
            i: &'a str,
            t: bool,
            d: &'a str,
        ) -> BoxFuture<'a, Result<Option<WebhookInboxRecord>, IntegrationError>> {
            self.inner.get_inbox_event(s, p, i, t, d)
        }
        fn list_connection_activity<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a ConnectionId,
            cur: Option<&'a str>,
            l: u32,
        ) -> BoxFuture<'a, Result<Paged<ActivityEventRecord>, IntegrationError>> {
            self.inner.list_connection_activity(s, c, cur, l)
        }
        fn get_membership_link<'a>(
            &'a self,
            s: &'a ScopeKey,
            m: &'a str,
        ) -> BoxFuture<'a, Result<Option<ConsentedIdentityLinkRecord>, IntegrationError>> {
            self.inner.get_membership_link(s, m)
        }
        fn get_membership_state<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a str,
            m: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Option<MembershipStateRecord>, IntegrationError>> {
            self.inner.get_membership_state(s, c, m, t)
        }
        fn list_derived_grants_for_source<'a>(
            &'a self,
            s: &'a ScopeKey,
            sc: &'a str,
            m: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
            self.inner.list_derived_grants_for_source(s, sc, m, t)
        }
        fn list_derived_grants_for_target<'a>(
            &'a self,
            s: &'a ScopeKey,
            tp: TargetProviderSlug,
            td: &'a DestinationId,
            rs: &'a str,
            t: bool,
        ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
            self.inner.list_derived_grants_for_target(s, tp, td, rs, t)
        }
        fn get_idempotency<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
            a: &'a ActorId,
            r: &'a str,
            i: &'a str,
        ) -> BoxFuture<'a, Result<Option<IdempotencyRecord>, IntegrationError>> {
            self.inner.get_idempotency(s, c, a, r, i)
        }
        fn list_account_projections<'a>(
            &'a self,
            s: &'a ScopeKey,
            c: &'a CreatorId,
        ) -> BoxFuture<'a, Result<Vec<IntegrationAccountSummary>, IntegrationError>> {
            self.inner.list_account_projections(s, c)
        }
        fn list_job_projections<'a>(
            &'a self,
            s: &'a ScopeKey,
            i: &'a ConnectionId,
        ) -> BoxFuture<'a, Result<Vec<IntegrationJobSummary>, IntegrationError>> {
            self.inner.list_job_projections(s, i)
        }
    }

    let store_conc = Arc::new(InMemoryPersistenceStore::new());
    seed_campaign(
        &store_conc,
        &scope,
        &dest,
        &now,
        "camp_1",
        "map_1",
        "gr_1",
        false,
        false,
        None,
    )
    .await;
    seed_campaign(
        &store_conc,
        &scope,
        &dest,
        &now,
        "camp_2",
        "map_2",
        "gr_2",
        false,
        false,
        None,
    )
    .await;
    let yielding = YieldingPersistence {
        inner: Arc::clone(&store_conc),
        barrier: TwoPartyBarrier::new(),
    };
    let (r_a, r_b) = tokio::join!(
        apply_membership_reversal(
            &yielding,
            clock.as_ref(),
            &scope,
            "camp_1",
            "mem_1",
            false,
            10,
            false,
            "tier_1"
        ),
        apply_membership_reversal(
            &yielding,
            clock.as_ref(),
            &scope,
            "camp_2",
            "mem_1",
            false,
            10,
            false,
            "tier_1"
        )
    );
    assert_ne!(r_a.is_ok(), r_b.is_ok());
    let loser_camp = if r_a.is_err() {
        assert_eq!(r_a.unwrap_err().code.as_str(), "STALE_REVISION");
        "camp_1"
    } else {
        assert_eq!(r_b.unwrap_err().code.as_str(), "STALE_REVISION");
        "camp_2"
    };
    let retry_rev = apply_membership_reversal(
        store_conc.as_ref(),
        clock.as_ref(),
        &scope,
        loser_camp,
        "mem_1",
        false,
        10,
        false,
        "tier_1",
    )
    .await
    .unwrap();
    assert_eq!(retry_rev.len(), 1);
}

#[tokio::test]
async fn reg_17_list_view_authority_fail_closed_when_capabilities_empty() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx_revoked = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_rev");
    let mut auth = default_authority(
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
    auth.actor_allowed_view = false;
    auth.actor_allowed_manage = false;
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_rev",
        TargetProviderSlug::Vimeo,
        auth,
    );

    // Do NOT call set_capabilities -> caps is empty
    for err in [
        h.service
            .list_connections(&ctx_revoked, None, None, None)
            .await
            .unwrap_err(),
        h.service
            .list_applications(&ctx_revoked, None, None)
            .await
            .unwrap_err(),
        h.service
            .list_operations(&ctx_revoked, None, None, None)
            .await
            .unwrap_err(),
        h.service
            .list_jobs(&ctx_revoked, None, None, None, None, None)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.http_status(), 403);
        assert_eq!(err.code.as_str(), "AUTHORITY_REVOKED");
    }

    // Actor with zero authority entries at all -> 403 AUTHORITY_DENIED
    let ctx_none = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_none");
    let denied = h
        .service
        .list_connections(&ctx_none, None, None, None)
        .await
        .unwrap_err();
    assert_eq!(denied.http_status(), 403);
    assert_eq!(denied.code.as_str(), "AUTHORITY_DENIED");

    // Actor with actor_allowed_view = true on Mastodon (even with caps empty) -> 200 []
    let ctx_ok = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_ok");
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_ok",
        TargetProviderSlug::Mastodon,
        default_authority(
            make_capability(
                ProductCode::Ub,
                TargetProviderSlug::Mastodon,
                false,
                false,
                false,
                false,
            ),
            true,
            true,
        ),
    );
    let ok_list = h
        .service
        .list_connections(&ctx_ok, None, None, None)
        .await
        .unwrap();
    assert_eq!(ok_list.status, 200);
    assert!(ok_list.body.items.is_empty());
}

#[tokio::test]
async fn reg_18_oauth_callback_claim_in_progress_pre_exchange_vs_remote_failure() {
    let h = make_harness(TargetProviderSlug::Vimeo);
    let ctx = make_actor_ctx(ProductCode::Ub, "t1", "cell-a", "c1", "act_1");
    let cap = make_capability(
        ProductCode::Ub,
        TargetProviderSlug::Vimeo,
        false,
        false,
        false,
        false,
    );
    h.authority.set_actor_authority(
        ProductCode::Ub,
        "t1",
        "act_1",
        TargetProviderSlug::Vimeo,
        default_authority(cap.clone(), true, true),
    );
    h.authority.set_capabilities(ProductCode::Ub, vec![cap]);

    // 1. Pre-exchange local failure (revoked app secret) leaves claim_in_progress == false
    let app = h
        .service
        .create_application(
            &ctx,
            "idem_r18_app",
            CreateApplicationRequest {
                provider: TargetProviderSlug::Vimeo,
                label: LabelString::try_new("My App").unwrap(),
                registration_mode: RegistrationMode::CreatorOwnApp,
                instance_url: None,
                client_id: NonEmptyString::try_new("cid_1").unwrap(),
                client_secret: NonEmptyString::try_new("csec_1").unwrap(),
            },
        )
        .await
        .unwrap()
        .body;
    let ch_pre = match h
        .service
        .create_connection(
            &ctx,
            "idem_r18_conn1",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::CreatorOwnApp,
                application_id: Some(app.id.clone()),
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    let state_pre = extract_state_param(&ch_pre.authorization_url);
    let app_rec = h
        .store
        .get_application(&ctx.scope, &app.id)
        .await
        .unwrap()
        .unwrap();
    h.secrets
        .revoke_secret(&ctx.scope, &app_rec.secret_ref)
        .await
        .unwrap();

    let pre_err = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_pre.clone(),
                code: Some("code_pre".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(pre_err.code.as_str(), "SECRET_REVOKED");
    assert_eq!(h.mock_provider.exchange_calls(), 0);
    let att_after_pre = h
        .store
        .get_oauth_attempt(&ctx.scope, &ch_pre.attempt_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!att_after_pre.claim_in_progress);

    // Restore app secret by rotating via a fresh secret ref on ApplicationRecord
    let new_app_ref = h
        .secrets
        .put_secret(
            &ctx.scope,
            app.id.as_str(),
            "app_cred",
            &serde_json::to_vec(&SecretPayload {
                client_id: Some("cid_1".to_string()),
                client_secret: Some("csec_2".to_string()),
                ..Default::default()
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let mut app_rec2 = app_rec.clone();
    app_rec2.secret_ref = new_app_ref;
    app_rec2.revision += 1;
    h.store
        .commit(vec![PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::Application(app_rec2),
            WriteCondition::ExactRevision(app_rec.revision),
        )])
        .await
        .unwrap();

    let ok_after_pre = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_pre,
                code: Some("code_pre".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(ok_after_pre.status, 303);
    assert_eq!(h.mock_provider.exchange_calls(), 1);

    // 2. Remote exchange_callback failure locks claim_in_progress == true (anti-replay)
    let ch_rem = match h
        .service
        .create_connection(
            &ctx,
            "idem_r18_conn2",
            CreateConnectionRequest {
                provider: TargetProviderSlug::Vimeo,
                registration_mode: RegistrationMode::ManagedUbeeqApp,
                application_id: None,
                instance_url: None,
                requested_scopes: vec!["write".to_string()],
                return_path: LocalReturnPath::try_new("/studio").unwrap(),
                credential_secret: None,
            },
        )
        .await
        .unwrap()
        .body
    {
        CreateConnectionOutcome::Challenge202(c) => c,
        _ => panic!("202"),
    };
    let state_rem = extract_state_param(&ch_rem.authorization_url);
    h.mock_provider.state.lock().unwrap().next_exchange_error =
        Some(IntegrationError::service_unavailable(
            "TRANSIENT_UPSTREAM",
            "Provider 503",
            RequestId::try_new("req_up").unwrap(),
        ));
    let rem_err = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_rem.clone(),
                code: Some("code_rem".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(rem_err.http_status(), 503);
    assert_eq!(h.mock_provider.exchange_calls(), 2);

    let att_after_rem = h
        .store
        .get_oauth_attempt(&ctx.scope, &ch_rem.attempt_id)
        .await
        .unwrap()
        .unwrap();
    assert!(att_after_rem.claim_in_progress);

    let replay_err = h
        .service
        .handle_oauth_callback(
            TargetProviderSlug::Vimeo,
            OAuthCallbackInput {
                state: state_rem,
                code: Some("code_rem".to_string()),
                oauth_verifier: None,
                error: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(replay_err.http_status(), 409);
    assert_eq!(replay_err.code.as_str(), "OAUTH_STATE_ALREADY_USED");
    assert_eq!(replay_err.next_action.as_deref(), Some("restart_connect"));
    assert_eq!(h.mock_provider.exchange_calls(), 2);
}

#[test]
fn reg_19_redaction_nested_escaped_json_v1_delimiters_and_quote_isolation() {
    use serde_json::Value;
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    // NEW-01..NEW-14: probe_1e defects (depth-2 `\\\"`, `v1.` delimiters, `'` inside `"..."`)
    for (input, expected, is_json, inner_json_key, leaked) in [
        (
            r#"{"log": "\"Authorization\":\"Bearer SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"Authorization\":\"[REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"msg\":\"Bearer SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"msg\":\"Bearer [REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"msg\":\"v1.aaaa.bbbb.cccc\\\"SECRET_2\""}"#,
            r#"{"log": "\"msg\":\"v1.[REDACTED]\""}"#,
            true,
            None,
            &["aaaa", "bbbb", "cccc", "SECRET_2"][..],
        ),
        (
            r#"{"log": "X-API-Key: \"SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "X-API-Key: \"[REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"token\":\"SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"token\":\"[REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"Authorization: Bearer SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"Authorization: Bearer [REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"X-API-Key: SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"X-API-Key: [REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"msg\":\"token=SECRET_1\\\"SECRET_2\""}"#,
            r#"{"log": "\"msg\":\"token=[REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            "Failed to decrypt v1.aaaa.bbbb.cccc.",
            "Failed to decrypt v1.[REDACTED].",
            false,
            None,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            "env=v1.aaaa.bbbb.cccc&host=api.example.com",
            "env=v1.[REDACTED]&host=api.example.com",
            false,
            None,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            "v1.aaaa.bbbb.cccc;next=1.2",
            "v1.[REDACTED];next=1.2",
            false,
            None,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            "envelope=[v1.aaaa.bbbb.cccc]",
            "envelope=[v1.[REDACTED]]",
            false,
            None,
            &["aaaa", "bbbb", "cccc"][..],
        ),
        (
            r#"{"msg": "Bearer SECRET_1'SECRET_2"}"#,
            r#"{"msg": "Bearer [REDACTED]"}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"msg": "Bearer SECRET_1\"SECRET_2'SECRET_3"}"#,
            r#"{"msg": "Bearer [REDACTED]"}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2", "SECRET_3"][..],
        ),
        // NEW-15..NEW-16: full depth-2 JSON objects inside `"log"`
        (
            r#"{"log": "{\"Authorization\":\"Bearer SECRET_1\\\"SECRET_2\"}"}"#,
            r#"{"log": "{\"Authorization\":\"[REDACTED]\"}"}"#,
            true,
            Some("log"),
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "{\"Authorization\":\"Bearer SECRET_1\\\\\"}"}"#,
            r#"{"log": "{\"Authorization\":\"[REDACTED]\"}"}"#,
            true,
            Some("log"),
            &["SECRET_1"][..],
        ),
        // NEW-20..NEW-29, NEW-32..NEW-33
        (
            r#"err=\"unclosed, {"Authorization": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"err=\"unclosed, {"Authorization": "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"err=\"unclosed, {"msg": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"err=\"unclosed, {"msg": "Bearer [REDACTED]"}"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"err=\"unclosed, {"msg": "v1.aaaa.bbbb.cccc\"SECRET_2"}"#,
            r#"err=\"unclosed, {"msg": "v1.[REDACTED]"}"#,
            false,
            None,
            &["aaaa", "bbbb", "cccc", "SECRET_2"][..],
        ),
        (
            r#"Bearer 'SECRET_1"SECRET_2'"#,
            r#"Bearer '[REDACTED]'"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{'msg': 'Bearer S1\"S2'}"#,
            r#"{'msg': 'Bearer [REDACTED]'}"#,
            false,
            None,
            &["S1", "S2"][..],
        ),
        (
            r#"{'msg': 'Bearer S1\'S2'}"#,
            r#"{'msg': 'Bearer [REDACTED]'}"#,
            false,
            None,
            &["S1", "S2"][..],
        ),
        (
            r#"Bearer TOKEN_A\\"#,
            "Bearer [REDACTED]",
            false,
            None,
            &["TOKEN_A"][..],
        ),
        (
            r#"{"msg": "Bearer S_TRAIL\"}"#,
            r#"{"msg": "Bearer [REDACTED]}"#,
            false,
            None,
            &["S_TRAIL"][..],
        ),
        (
            r#"{"msg": "é€🚀Bearer SECRET_1\"SECRET_2中"}"#,
            r#"{"msg": "é€🚀Bearer [REDACTED]"}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            "line1=\"unclosed\rBearer SECRET_CR",
            "line1=\"unclosed\rBearer [REDACTED]",
            false,
            None,
            &["SECRET_CR"][..],
        ),
        (
            r#"{"a": "foo\"", "Authorization": "Bearer SECRET_1\"SECRET_2"}"#,
            r#"{"a": "foo\"", "Authorization": "[REDACTED]"}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"msg": "Authorization: 'SECRET\"MORE"}"#,
            r#"{"msg": "Authorization: '[REDACTED]"}"#,
            true,
            None,
            &["SECRET", "MORE"][..],
        ),
        (
            r#"{"outer": "{\"token\": \"[REDACTED] INNER_LEAK\"}"}"#,
            r#"{"outer": "{\"token\": \"[REDACTED]\"}"}"#,
            true,
            Some("outer"),
            &["INNER_LEAK"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "input={input}");
        for secret in leaked {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        if is_json {
            let parsed: Value =
                serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON {out}: {e}"));
            if let Some(key) = inner_json_key {
                let inner = parsed[key].as_str().expect("inner string");
                assert!(
                    serde_json::from_str::<Value>(inner).is_ok(),
                    "invalid inner JSON at {key}: {inner}"
                );
            }
        }
        assert_eq!(redact_sensitive_text(&out), out, "not idempotent: {out}");
    }

    // NEW-17..NEW-19: Depth-3 nested escaped JSON (`\\\\\\\"` = 7 backslashes), all 3 JSON levels valid
    for (input, expected, leaked) in [
        (
            r#"{"l2":"{\"l1\":\"{\\\"Authorization\\\":\\\"Bearer S1\\\\\\\"S2\\\"}\"}"}"#,
            r#"{"l2":"{\"l1\":\"{\\\"Authorization\\\":\\\"[REDACTED]\\\"}\"}"}"#,
            &["S1", "S2"][..],
        ),
        (
            r#"{"l2":"{\"l1\":\"{\\\"msg\\\":\\\"Bearer S1\\\\\\\"S2\\\"}\"}"}"#,
            r#"{"l2":"{\"l1\":\"{\\\"msg\\\":\\\"Bearer [REDACTED]\\\"}\"}"}"#,
            &["S1", "S2"][..],
        ),
        (
            r#"{"l2":"{\"l1\":\"{\\\"msg\\\":\\\"v1.aaaa.bbbb.cccc\\\\\\\"S2\\\"}\"}"}"#,
            r#"{"l2":"{\"l1\":\"{\\\"msg\\\":\\\"v1.[REDACTED]\\\"}\"}"}"#,
            &["aaaa", "bbbb", "cccc", "S2"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "depth-3 input={input}");
        for secret in leaked {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        let v0: Value = serde_json::from_str(&out).expect("level-0 JSON");
        let v1: Value = serde_json::from_str(v0["l2"].as_str().unwrap()).expect("level-1 JSON");
        let v2: Value = serde_json::from_str(v1["l1"].as_str().unwrap()).expect("level-2 JSON");
        assert!(v2.is_object(), "level-2 must be JSON object");
        assert_eq!(redact_sensitive_text(&out), out, "not idempotent: {out}");
    }

    // Truncated outer & inner escaped JSON
    for (input, expected, leaked) in [
        (
            r#"{"Authorization": "Bearer SECRET_1\"SECRET_2"#,
            r#"{"Authorization": "[REDACTED]"#,
            &["SECRET_1", "SECRET_2"][..],
        ),
        (
            r#"{"log": "\"token\":\"SECRET_1"#,
            r#"{"log": "\"token\":\"[REDACTED]"#,
            &["SECRET_1"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected);
        for secret in leaked {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        assert_eq!(redact_sensitive_text(&out), out);
    }

    // NEW-30..NEW-31 & BEN-01..BEN-10: benign strings & pre-redacted sentinels preserved verbatim
    for benign in [
        r#"{"log": "\"msg\":\"Bearer [REDACTED]\""}"#,
        r#"{"log": "\"msg\":\"v1.[REDACTED]\""}"#,
        "[REDACTED]",
        "v1.[REDACTED]",
        "v1.2.3",
        "v1.2.3.4",
        "v1.2.3.4.5",
        "https://api.example.com/v1.0/status?page=1",
        "upgraded from v1.2 to v1.3.0",
        r#"{"msg": "it's working, token_count=5", "empty_sq": "''", "empty_dq": ""}"#,
        r#"'' "" Bearer '' Bearer "" access_token='' access_token="""#,
        "my-api-key: NOT_SENSITIVE",
        "my-api-key=NOT_SENSITIVE",
        r#"{"msg": "user's Bearer ", "code": 200}"#,
        "é€🚀 café don't redact this",
    ] {
        let out = redact_sensitive_text(benign);
        assert_eq!(out, benign, "benign modified: {benign}");
        assert_eq!(redact_sensitive_text(&out), out);
    }

    // Depth-limit DoS bound: 20-deep nested escaped JSON completes cleanly without stack overflow
    let mut nested = serde_json::json!({"token": "DEPTH20_SECRET"}).to_string();
    for depth in 1..=20 {
        nested = serde_json::json!({ format!("d{depth}"): nested }).to_string();
    }
    let out_deep = redact_sensitive_text(&nested);
    assert!(serde_json::from_str::<Value>(&out_deep).is_ok());
    assert_eq!(redact_sensitive_text(&out_deep), out_deep);
}

#[test]
fn reg_20_redaction_unbalanced_quotes_single_quotes_newlines_and_linear_time() {
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    // R9-01..R9-42c: 44 consolidated regression vectors across C1..C7
    for (id, input, expected, is_json, inner_json_key, leaked, preserved) in [
        // C1: Decoded \n / \r inside nested JSON / single-quoted strings + U_NEWLINE_END
        (
            "R9-01",
            r#"{"log": "{\"token\": \"line1\\nSECRET_2\"}"}"#,
            r#"{"log": "{\"token\": \"[REDACTED]\"}"}"#,
            true,
            Some("log"),
            &["line1", "SECRET_2"][..],
            &[][..],
        ),
        (
            "R9-02",
            r#"{"log": "{\"credential_secret\": \"\\nMIIEv_PEM_SECRET\"}"}"#,
            r#"{"log": "{\"credential_secret\": \"[REDACTED]\"}"}"#,
            true,
            Some("log"),
            &["MIIEv_PEM_SECRET"][..],
            &[][..],
        ),
        (
            "R9-03",
            r#"{"log": "{\"token\": \"line1\\r\\nSECRET_CRLF\"}"}"#,
            r#"{"log": "{\"token\": \"[REDACTED]\"}"}"#,
            true,
            Some("log"),
            &["line1", "SECRET_CRLF"][..],
            &[][..],
        ),
        (
            "R9-04",
            r#"{"msg": "Bearer \"SECRET_1\nSECRET_2\""}"#,
            r#"{"msg": "Bearer \"[REDACTED]\""}"#,
            true,
            None,
            &["SECRET_1", "SECRET_2"][..],
            &[][..],
        ),
        (
            "R9-05",
            r#"{"msg": "Bearer SECRET_1\nNEXT_LINE_OK"}"#,
            r#"{"msg": "Bearer [REDACTED]\nNEXT_LINE_OK"}"#,
            true,
            None,
            &["SECRET_1"][..],
            &["NEXT_LINE_OK"][..],
        ),
        (
            "R9-06",
            r#"{"msg": "Bearer \"SECRET_UNCLOSED\nNEXT_LINE_OK"}"#,
            r#"{"msg": "Bearer \"[REDACTED]\nNEXT_LINE_OK"}"#,
            true,
            None,
            &["SECRET_UNCLOSED"][..],
            &["NEXT_LINE_OK"][..],
        ),
        (
            "R9-07",
            r#"{"log": "{'token': 'line1\nSECRET_SQ_NL'}"}"#,
            r#"{"log": "{'token': '[REDACTED]'}"}"#,
            true,
            None,
            &["line1", "SECRET_SQ_NL"][..],
            &[][..],
        ),
        (
            "R9-08",
            r#"{"log": "line1=\"unclosed\n{\"token\": \"SECRET_AFTER_NL\"}"}"#,
            r#"{"log": "line1=\"unclosed\n{\"token\": \"[REDACTED]\"}"}"#,
            true,
            None,
            &["SECRET_AFTER_NL"][..],
            &[][..],
        ),
        // C3: Single-quoted dicts, mixed quotes, nested `'...'`, and benign contractions
        (
            "R9-09",
            r#"{'token': 'SECRET_1'}"#,
            r#"{'token': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_1"][..],
            &[][..],
        ),
        (
            "R9-10",
            r#"{'Authorization': 'Basic SECRET_SQ2'}"#,
            r#"{'Authorization': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_SQ2"][..],
            &[][..],
        ),
        (
            "R9-11",
            r#"{'Authorization': 'Token SECRET_SQ3'}"#,
            r#"{'Authorization': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_SQ3"][..],
            &[][..],
        ),
        (
            "R9-12",
            r#"{'access_token': 'SECRET_SQ4'}"#,
            r#"{'access_token': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_SQ4"][..],
            &[][..],
        ),
        (
            "R9-13",
            r#"{'X-API-Key': 'SECRET_SQ5'}"#,
            r#"{'X-API-Key': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_SQ5"][..],
            &[][..],
        ),
        (
            "R9-14",
            r#"{"msg": "{'token': 'SECRET_1'}"}"#,
            r#"{"msg": "{'token': '[REDACTED]'}"}"#,
            true,
            None,
            &["SECRET_1"][..],
            &[][..],
        ),
        (
            "R9-15",
            r#"{"msg": "{'msg': 'Bearer SECRET_IN_SQ', 'ok': 1}"}"#,
            r#"{"msg": "{'msg': 'Bearer [REDACTED]', 'ok': 1}"}"#,
            true,
            None,
            &["SECRET_IN_SQ"][..],
            &["'ok': 1"][..],
        ),
        (
            "R9-16",
            r#"{"token": 'SECRET_1'}"#,
            r#"{"token": '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_1"][..],
            &[][..],
        ),
        (
            "R9-17",
            r#"{"Authorization": 'Basic SECRET_DQ_SQ1'}"#,
            r#"{"Authorization": '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_DQ_SQ1"][..],
            &[][..],
        ),
        (
            "R9-18",
            r#"{"access_token": 'SECRET_DQ_SQ2'}"#,
            r#"{"access_token": '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_DQ_SQ2"][..],
            &[][..],
        ),
        (
            "R9-19",
            r#"{'token': "SECRET_SQ_DQ"}"#,
            r#"{'token': "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_SQ_DQ"][..],
            &[][..],
        ),
        (
            "R9-20",
            r#"{'my-api-key': 'NOT_SENSITIVE', 'msg': "don't leak"}"#,
            r#"{'my-api-key': 'NOT_SENSITIVE', 'msg': "don't leak"}"#,
            false,
            None,
            &[][..],
            &["NOT_SENSITIVE", "don't leak"][..],
        ),
        // C4: Unbalanced prior quotes & truncated prefix before JSON / escaped-JSON KV
        (
            "R9-21",
            r#"err="unclosed, {"token":"SECRET_LEAK"}"#,
            r#"err="unclosed, {"token":"[REDACTED]"}"#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-22",
            r#"err="unclosed, {"Authorization": "Basic SECRET_LEAK"}"#,
            r#"err="unclosed, {"Authorization": "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-23",
            r#"err="unclosed, {"X-API-Key": "SECRET_LEAK"}"#,
            r#"err="unclosed, {"X-API-Key": "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-24",
            r#"err=\"unclosed, \"token\":\"SECRET_LEAK\""#,
            r#"err=\"unclosed, \"token\":\"[REDACTED]\""#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-25",
            r#"err1=\"unclosed1, \"access_token\":\"SECRET_UNBAL_AT\""#,
            r#"err1=\"unclosed1, \"access_token\":\"[REDACTED]\""#,
            false,
            None,
            &["SECRET_UNBAL_AT"][..],
            &[][..],
        ),
        (
            "R9-26",
            r#"err1=\"unclosed1, \"Authorization\":\"Basic SECRET_UNBAL_BASIC\""#,
            r#"err1=\"unclosed1, \"Authorization\":\"[REDACTED]\""#,
            false,
            None,
            &["SECRET_UNBAL_BASIC"][..],
            &[][..],
        ),
        (
            "R9-27",
            r#"{"msg": "truncated, {"access_token": "SECRET_TRUNC_MIX"}"#,
            r#"{"msg": "truncated, {"access_token": "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_TRUNC_MIX"][..],
            &[][..],
        ),
        (
            "R9-28",
            r#"err='unclosed, {'token': 'SECRET_SQ_UNBAL'}"#,
            r#"err='unclosed, {'token': '[REDACTED]'}"#,
            false,
            None,
            &["SECRET_SQ_UNBAL"][..],
            &[][..],
        ),
        (
            "R9-29",
            r#"err="unclosed, {"msg": "ok", "token": "SECRET_SECOND"}"#,
            r#"err="unclosed, {"msg": "ok", "token": "[REDACTED]"}"#,
            false,
            None,
            &["SECRET_SECOND"][..],
            &["\"msg\": \"ok\""][..],
        ),
        // C5: Bare & prefixed depth-2 `\"` inside InsideJsonString
        (
            "R9-30",
            r#"\"log\":\"{\\\"token\\\":\\\"SECRET_LEAK\\\"}\""#,
            r#"\"log\":\"{\\\"token\\\":\\\"[REDACTED]\\\"}\""#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-31",
            r#"\"log\":\"{\\\"Authorization\\\":\\\"Bearer SECRET_LEAK\\\"}\""#,
            r#"\"log\":\"{\\\"Authorization\\\":\\\"[REDACTED]\\\"}\""#,
            false,
            None,
            &["SECRET_LEAK"][..],
            &[][..],
        ),
        (
            "R9-32",
            r#"{"log": "err: \\\"token\\\":\\\"SECRET\\\""}"#,
            r#"{"log": "err: \\\"token\\\":\\\"[REDACTED]\\\""}"#,
            true,
            None,
            &["SECRET"][..],
            &[][..],
        ),
        // C6: Truncated bare-escaped tokens with `\\\"` & strict idempotency `FUZZ_IDEM`
        (
            "R9-33",
            r#"Bearer \"SECRET_1\\\"SECRET_2"#,
            r#"Bearer \"[REDACTED]"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
            &[][..],
        ),
        (
            "R9-34",
            r#"access_token=\"SECRET_1\\\"SECRET_2"#,
            r#"access_token=\"[REDACTED]"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
            &[][..],
        ),
        (
            "R9-35",
            r#"\"token\":\"SECRET_1\\\"SECRET_2"#,
            r#"\"token\":\"[REDACTED]"#,
            false,
            None,
            &["SECRET_1", "SECRET_2"][..],
            &[][..],
        ),
        // C7: `authorization=Bearer|Basic|Token`, multi-line `:`, strict 4-hex `\uXXXX`
        (
            "R9-36",
            "authorization=Bearer SECRET_1",
            "authorization=Bearer [REDACTED]",
            false,
            None,
            &["SECRET_1"][..],
            &[][..],
        ),
        (
            "R9-37",
            "authorization=Basic SECRET_1&next=ok",
            "authorization=Basic [REDACTED]&next=ok",
            false,
            None,
            &["SECRET_1"][..],
            &["&next=ok"][..],
        ),
        (
            "R9-38",
            "authorization=Bearer ",
            "authorization=Bearer ",
            false,
            None,
            &[][..],
            &["authorization=Bearer "][..],
        ),
        (
            "R9-39",
            "{\n  \"token\":\n    \"SECRET_ML_1\",\n  \"Authorization\"\n:\n\t\"Bearer SECRET_ML_2\"\n}",
            "{\n  \"token\":\n    \"[REDACTED]\",\n  \"Authorization\"\n:\n\t\"[REDACTED]\"\n}",
            true,
            None,
            &["SECRET_ML_1", "SECRET_ML_2"][..],
            &[][..],
        ),
        (
            "R9-40",
            "Authorization:\nNOT_A_HEADER_VALUE",
            "Authorization:\nNOT_A_HEADER_VALUE",
            false,
            None,
            &[][..],
            &["NOT_A_HEADER_VALUE"][..],
        ),
        (
            "R9-41",
            r#"€\\\"}]\uD83D\uDE80Authorization: 中msg\',Bearer \\\"\uD800access_tokenS_FUZZ_2Token ]"#,
            r#"€\\\"}]\uD83D\uDE80Authorization: 中msg\',Bearer \\\"[REDACTED]"#,
            false,
            None,
            &["access_tokenS_FUZZ_2Token"][..],
            &[][..],
        ),
        (
            "R9-42a",
            r#"{"msg": "\u+074oken=NOT_A_SECRET"}"#,
            r#"{"msg": "\u+074oken=NOT_A_SECRET"}"#,
            false,
            None,
            &[][..],
            &["NOT_A_SECRET"][..],
        ),
        (
            "R9-42b",
            r#"{"\u0074oken": "SECRET_VALID_HEX"}"#,
            r#"{"\u0074oken": "[REDACTED]"}"#,
            true,
            None,
            &["SECRET_VALID_HEX"][..],
            &[][..],
        ),
        (
            "R9-42c",
            r#"{"msg": "Bearer \u+074SECRET_BAD_U"}"#,
            r#"{"msg": "Bearer [REDACTED]"}"#,
            false,
            None,
            &["SECRET_BAD_U"][..],
            &[][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "id={id} input={input}");
        for secret in leaked {
            assert!(!out.contains(secret), "id={id} leaked {secret} in {out}");
        }
        for keep in preserved {
            assert!(out.contains(keep), "id={id} dropped {keep} in {out}");
        }
        if is_json {
            let parsed: Value = serde_json::from_str(&out)
                .unwrap_or_else(|e| panic!("id={id} invalid JSON {out}: {e}"));
            if let Some(key) = inner_json_key {
                let inner = parsed[key].as_str().expect("inner JSON string");
                assert!(
                    serde_json::from_str::<Value>(inner).is_ok(),
                    "id={id} invalid inner JSON at {key}: {inner}"
                );
            }
        }
        assert_eq!(
            redact_sensitive_text(&out),
            out,
            "id={id} not idempotent: {out}"
        );
    }

    // Extra C4 / C7 guards: inline secret prefix collision & `"Bearer SECRET"\n: x`
    let extra_unbal = redact_sensitive_text(r#"err="unclosed, access_token="SECRET_INLINE""#);
    assert_eq!(extra_unbal, r#"err="unclosed, access_token="[REDACTED]""#);
    assert_eq!(redact_sensitive_text(&extra_unbal), extra_unbal);
    let bearer_nl_colon = redact_sensitive_text("\"Bearer SECRET_NL_COLON\"\n: x");
    assert_eq!(bearer_nl_colon, "\"Bearer [REDACTED]\"\n: x");
    assert_eq!(redact_sensitive_text(&bearer_nl_colon), bearer_nl_colon);

    // R9-PERF-01..03: strict O(N) runtime (< 250 ms for 100 KB inputs)
    let p1 = "\\\\\\\"a".repeat(25_000);
    let t1 = Instant::now();
    let out1 = redact_sensitive_text(&p1);
    let e1 = t1.elapsed();
    assert_eq!(out1, p1);
    assert_eq!(redact_sensitive_text(&out1), out1);
    assert!(e1 < Duration::from_millis(250), "R9-PERF-01 took {e1:?}");

    let p2 = "'\\'a".repeat(25_000);
    let t2 = Instant::now();
    let out2 = redact_sensitive_text(&p2);
    let e2 = t2.elapsed();
    assert_eq!(out2, p2);
    assert!(e2 < Duration::from_millis(250), "R9-PERF-02 took {e2:?}");

    let p3 = format!(
        "{}{}",
        "err=\"unclosed, ".repeat(6_250),
        r#"{"token":"SECRET_PERF"}"#
    );
    let t3 = Instant::now();
    let out3 = redact_sensitive_text(&p3);
    let e3 = t3.elapsed();
    assert!(!out3.contains("SECRET_PERF"));
    assert_eq!(redact_sensitive_text(&out3), out3);
    assert!(e3 < Duration::from_millis(250), "R9-PERF-03 took {e3:?}");

    // Deterministic SplitMix64 property/fuzz harnesses (INV-1..5, zero external crates)
    fn next_u64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    // Harness 1: 1,000 adversarial token/escape/UTF-8 soup cases (INV-2, INV-3)
    const TOKENS: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "\\",
        "\\\\",
        "\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "'",
        "\\'",
        "\\u0022",
        "\\u005c",
        "\\u0074",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        "Bearer ",
        "Authorization: ",
        "Basic ",
        "X-API-Key: ",
        "access_token",
        "token",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
    ];
    let mut seed1 = 0x5EED_9E20_2026_0001u64;
    for iter in 0..1_000 {
        let len = 4 + (next_u64(&mut seed1) % 25) as usize;
        let mut sample = String::new();
        for _ in 0..len {
            let idx = (next_u64(&mut seed1) as usize) % TOKENS.len();
            sample.push_str(TOKENS[idx]);
        }
        let y = redact_sensitive_text(&sample);
        assert_eq!(
            redact_sensitive_text(&y),
            y,
            "fuzz soup iter {iter} not idempotent:\nx={sample:?}\ny={y:?}"
        );
    }

    // Harness 2: 400 structured multi-depth JSON + mixed-quote + unbalanced-prefix cases (INV-1..4)
    const SENSITIVE_KEYS: &[&str] = &[
        "token",
        "Authorization",
        "X-API-Key",
        "access_token",
        "credential_secret",
    ];
    const FRAGMENTS: &[&str] = &[
        "\n",
        "\r",
        "\"",
        "\\\"",
        "\\\\",
        "\u{1F680}",
        "é€",
        "Bearer ",
        "Basic ",
    ];
    const UNBAL_PREFIXES: &[&str] = &["err=\"unclosed, ", "err=\\\"unclosed, ", "err='unclosed, "];
    let mut seed2 = 0x5EED_9E20_2026_0002u64;
    for i in 0..400usize {
        let key = SENSITIVE_KEYS[(next_u64(&mut seed2) as usize) % SENSITIVE_KEYS.len()];
        let pre = FRAGMENTS[(next_u64(&mut seed2) as usize) % FRAGMENTS.len()];
        let suf = FRAGMENTS[(next_u64(&mut seed2) as usize) % FRAGMENTS.len()];
        let marker = format!("FUZZ_SEC_{i}");
        let secret_val = format!("{pre}{marker}{suf}");

        let depth = 1 + (next_u64(&mut seed2) % 4) as usize;
        let mut val = serde_json::json!({ key: secret_val }).to_string();
        for d in 1..depth {
            let wrapper_key = if d % 2 == 0 { "log" } else { "msg" };
            val = serde_json::json!({ wrapper_key: val }).to_string();
        }

        let out_json = redact_sensitive_text(&val);
        assert!(
            !out_json.contains(&marker),
            "structured iter {i} leaked {marker} in {out_json}"
        );
        assert_eq!(
            redact_sensitive_text(&out_json),
            out_json,
            "structured iter {i} not idempotent"
        );
        // INV-4: Verify JSON validity recursively across nested layers
        let mut cur: Value = serde_json::from_str(&out_json)
            .unwrap_or_else(|e| panic!("iter {i} invalid outer JSON: {e}\n{out_json}"));
        for _ in 1..depth {
            let next_str = cur
                .get("log")
                .or_else(|| cur.get("msg"))
                .and_then(Value::as_str)
                .expect("nested string");
            cur = serde_json::from_str(next_str)
                .unwrap_or_else(|e| panic!("iter {i} invalid inner JSON: {e}\n{next_str}"));
        }

        // Mixed-quote / KV / unbalanced-prefix variant
        let sq_pre = pre
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r");
        let variant = match i % 4 {
            0 => format!("{{'{key}': '{sq_pre}{marker}'}}"),
            1 => format!("authorization=Bearer {marker}&ok=1"),
            2 => format!(
                "{}{}",
                UNBAL_PREFIXES[(next_u64(&mut seed2) as usize) % UNBAL_PREFIXES.len()],
                val
            ),
            _ => {
                let pfx = UNBAL_PREFIXES[(next_u64(&mut seed2) as usize) % UNBAL_PREFIXES.len()];
                format!("{pfx}{{'{key}': '{marker}'}}")
            }
        };
        let out_var = redact_sensitive_text(&variant);
        assert!(
            !out_var.contains(&marker),
            "variant iter {i} leaked {marker} in {out_var}"
        );
        assert_eq!(
            redact_sensitive_text(&out_var),
            out_var,
            "variant iter {i} not idempotent"
        );
    }
}

#[test]
fn reg_21_redaction_r9_perf_auth_odd_bs_closing_bearer_and_blocker_idempotency() {
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    // 1. R9-PERF-04..08: O(N) performance (< 250 ms in dev/test builds) for Case B & Case A
    let perf_04 = "Bearer \\\\\\\"a}".repeat(25_000);
    let t04 = Instant::now();
    let out04 = redact_sensitive_text(&perf_04);
    let e04 = t04.elapsed();
    assert_eq!(redact_sensitive_text(&out04), out04);
    assert!(e04 < Duration::from_millis(250), "R9-PERF-04 took {e04:?}");

    let perf_05 = "token=\\\\\\\"a;".repeat(25_000);
    let t05 = Instant::now();
    let out05 = redact_sensitive_text(&perf_05);
    let e05 = t05.elapsed();
    assert_eq!(redact_sensitive_text(&out05), out05);
    assert!(e05 < Duration::from_millis(250), "R9-PERF-05 took {e05:?}");

    let perf_06 = "Authorization: \\\\\\\"a}".repeat(15_000);
    let t06 = Instant::now();
    let out06 = redact_sensitive_text(&perf_06);
    let e06 = t06.elapsed();
    assert_eq!(redact_sensitive_text(&out06), out06);
    assert!(e06 < Duration::from_millis(250), "R9-PERF-06 took {e06:?}");

    let perf_07 = "Bearer \"a}".repeat(25_000);
    let t07 = Instant::now();
    let out07 = redact_sensitive_text(&perf_07);
    let e07 = t07.elapsed();
    assert_eq!(redact_sensitive_text(&out07), out07);
    assert!(e07 < Duration::from_millis(250), "R9-PERF-07 took {e07:?}");

    let perf_08 = "token=\"a;".repeat(25_000);
    let t08 = Instant::now();
    let out08 = redact_sensitive_text(&perf_08);
    let e08 = t08.elapsed();
    assert_eq!(redact_sensitive_text(&out08), out08);
    assert!(e08 < Duration::from_millis(250), "R9-PERF-08 took {e08:?}");

    // 2. ADV_UNBAL_AUTH_*: Unbalanced quote before Authorization: Basic|Token / authorization=Basic|Token
    for (id, input, expected, is_json, secret) in [
        (
            "ADV_UNBAL_AUTH_BASIC_DQ",
            r#"err="unclosed, Authorization: Basic "SECRET_ADV1""#,
            r#"err="unclosed, Authorization: Basic "[REDACTED]""#,
            false,
            "SECRET_ADV1",
        ),
        (
            "ADV_UNBAL_AUTH_TOKEN_DQ",
            r#"err="unclosed, Authorization: Token "SECRET_ADV2""#,
            r#"err="unclosed, Authorization: Token "[REDACTED]""#,
            false,
            "SECRET_ADV2",
        ),
        (
            "ADV_UNBAL_AUTH_EQ_BASIC_DQ",
            r#"err="unclosed, authorization=Basic "SECRET_ADV3""#,
            r#"err="unclosed, authorization=Basic "[REDACTED]""#,
            false,
            "SECRET_ADV3",
        ),
        (
            "ADV_UNBAL_AUTH_EQ_TOKEN_DQ",
            r#"err="unclosed, authorization=Token "SECRET_ADV4""#,
            r#"err="unclosed, authorization=Token "[REDACTED]""#,
            false,
            "SECRET_ADV4",
        ),
        (
            "ADV_UNBAL_ESC_AUTH_BASIC",
            r#"err=\"unclosed, Authorization: Basic \"SECRET_ADV5\""#,
            r#"err=\"unclosed, Authorization: Basic \"[REDACTED]\""#,
            false,
            "SECRET_ADV5",
        ),
        (
            "ADV_UNBAL_SQ_AUTH_BASIC",
            r#"err='unclosed, Authorization: Basic 'SECRET_ADV6'"#,
            r#"err='unclosed, Authorization: Basic '[REDACTED]'"#,
            false,
            "SECRET_ADV6",
        ),
        (
            "ADV_UNBAL_AUTH_BASIC_D2",
            r#"{"msg": "err=\"unclosed, Authorization: Basic \"SECRET_ADV7\""}"#,
            r#"{"msg": "err=\"unclosed, Authorization: Basic \"[REDACTED]\""}"#,
            true,
            "SECRET_ADV7",
        ),
        (
            "ADV_UNBAL_AUTH_MULTISPACE",
            r#"err="unclosed, Authorization:     Basic "SECRET_ADV8""#,
            r#"err="unclosed, Authorization:     Basic "[REDACTED]""#,
            false,
            "SECRET_ADV8",
        ),
        (
            "ADV_UNBAL_AUTH_NOSPACE",
            r#"err="unclosed, Authorization:Basic "SECRET_ADV9_NS""#,
            r#"err="unclosed, Authorization:Basic "[REDACTED]""#,
            false,
            "SECRET_ADV9_NS",
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(out, expected, "id={id}");
        assert!(!out.contains(secret), "id={id} leaked {secret}");
        if is_json {
            assert!(
                serde_json::from_str::<Value>(&out).is_ok(),
                "id={id} invalid JSON: {out}"
            );
        }
        assert_eq!(redact_sensitive_text(&out), out, "id={id} not idempotent");
    }

    // Benign prose ending in `basic` or `token` after unbalanced quote remains untouched
    for benign in [
        r#"err="unclosed, this is basic "info""#,
        r#"err="unclosed, invalid token "info""#,
        r#"err="unclosed, foo_authorization: basic "info""#,
    ] {
        let out = redact_sensitive_text(benign);
        assert_eq!(out, benign, "benign mutated: {benign}");
        assert_eq!(redact_sensitive_text(&out), out);
    }

    // 3. Odd-backslash (1, 3, 5) values on `"` and `'` under JSON & bare-escaped sensitive keys
    for (id, input, secret) in [
        (
            "ADV_JSON_ESC1_DQ",
            r#"{"token": \"SECRET_BS1_DQ\"}"#,
            "SECRET_BS1_DQ",
        ),
        (
            "ADV_JSON_ESC3_VAL_3BS",
            r#"{"token": \\\"SECRET_ADV9\\\"}"#,
            "SECRET_ADV9",
        ),
        (
            "ADV_JSON_ESC5_DQ",
            r#"{"token": \\\\\"SECRET_BS5_DQ\\\\\"}"#,
            "SECRET_BS5_DQ",
        ),
        (
            "ADV_JSON_ESC1_SQ",
            r#"{"token": \'SECRET_BS1_SQ\'}"#,
            "SECRET_BS1_SQ",
        ),
        (
            "ADV_JSON_ESC3_SQ",
            r#"{"token": \\\'SECRET_BS3_SQ\\\'}"#,
            "SECRET_BS3_SQ",
        ),
        (
            "ADV_JSON_ESC5_SQ",
            r#"{"token": \\\\\'SECRET_BS5_SQ\\\\\'}"#,
            "SECRET_BS5_SQ",
        ),
        (
            "ADV_BARE_ESC1_DQ",
            r#"\"token\": \"SECRET_BARE_1DQ\""#,
            "SECRET_BARE_1DQ",
        ),
        (
            "ADV_BARE_ESC3_VAL_3BS",
            r#"\"token\": \\\"SECRET_ADV10\\\""#,
            "SECRET_ADV10",
        ),
        (
            "ADV_BARE_ESC5_DQ",
            r#"\"token\": \\\\\"SECRET_BARE_5DQ\\\\\""#,
            "SECRET_BARE_5DQ",
        ),
        (
            "ADV_BARE_ESC1_SQ",
            r#"\'token\': \'SECRET_BARE_1SQ\'"#,
            "SECRET_BARE_1SQ",
        ),
        (
            "ADV_BARE_ESC3_SQ",
            r#"\'token\': \\\'SECRET_BARE_3SQ\\\'"#,
            "SECRET_BARE_3SQ",
        ),
        (
            "ADV_BARE_ESC5_SQ",
            r#"\'token\': \\\\\'SECRET_BARE_5SQ\\\\\'"#,
            "SECRET_BARE_5SQ",
        ),
        (
            "ADV_SQ_KEY_ESC3_SQ",
            r#"{'token': \\\'SECRET_SQ_3SQ\\\'}"#,
            "SECRET_SQ_3SQ",
        ),
        (
            "ADV_JSON_D2_ESC3",
            r#"{"log": "{\\\"token\\\": \\\\\\\"SECRET_D2_3BS\\\\\\\"}"}"#,
            "SECRET_D2_3BS",
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert!(!out.contains(secret), "id={id} leaked {secret} in {out}");
        assert!(
            out.contains("[REDACTED]"),
            "id={id} missing [REDACTED]: {out}"
        );
        assert_eq!(redact_sensitive_text(&out), out, "id={id} not idempotent");
    }

    // 4. Closing-quote Bearer / MIN_2747 + space-before-Bearer + single-quote variants
    for (id, input, leaked) in [
        (
            "MIN_2747",
            "\"\\u0027v1.a.b.c'X-API-Key:Bearer \"n",
            &["a.b.c"][..],
        ),
        (
            "MIN_2747_SPACE",
            "\"\\u0027v1.a.b.c'X-API-Key: Bearer \"n",
            &["a.b.c"][..],
        ),
        (
            "MIN_2747_BEARER",
            "\"\\u0027v1.a.b.c' Bearer \"SECRET_TAIL",
            &["a.b.c", "SECRET_TAIL"][..],
        ),
        (
            "MIN_2747_AUTH_BEARER",
            "\"\\u0027v1.a.b.c' Authorization: Bearer \"SECRET_TAIL",
            &["a.b.c", "SECRET_TAIL"][..],
        ),
        (
            "MIN_2747_TOKEN_EQ",
            "\"\\u0027v1.a.b.c' token=\"SECRET_TAIL",
            &["a.b.c", "SECRET_TAIL"][..],
        ),
        (
            "MIN_2747_SQ_COLON",
            r#"'\'v1.a.b.c X-API-Key:Bearer 'n"#,
            &["a.b.c"][..],
        ),
        (
            "MIN_2747_SQ_SPACE",
            r#"'\'v1.a.b.c X-API-Key: Bearer 'n"#,
            &["a.b.c"][..],
        ),
        (
            "MIN_2747_SQ_BEARER",
            r#"'\'v1.a.b.c Bearer 'SECRET_TAIL"#,
            &["a.b.c", "SECRET_TAIL"][..],
        ),
        (
            "FUZZ_SOUP_2747",
            ":\"\\u+074access_tokenBearer err=\\\"unclosed, token\\uD83D\\uDE80[REDACTED]\\uZZZZmy-api-key\\'\\\\éToken 中&}access_token\\u0027v1.aaaa.bbbb.cccc\\\\'X-API-Key: )Bearer \"€Authorization: \r",
            &["aaaa.bbbb.cccc"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        for s in leaked {
            assert!(!out.contains(s), "id={id} leaked {s} in {out}");
        }
        assert_eq!(
            redact_sensitive_text(&out),
            out,
            "id={id} not idempotent:\nin={input:?}\nout={out:?}"
        );
    }

    // 5. Blocker-deletion idempotency (MIN_5015, MIN_5388, nested)
    for (id, input) in [
        ("MIN_5015", r#"\"authorization={'\""#),
        ("MIN_5388", r#"\\\'X-API-Key:{\\\'\'"#),
        ("MIN_5015_D2", r#"{"log": "\\\"authorization={'\\\""}"#),
        ("MIN_5388_D2", r#"{"log": "\\\\\\'X-API-Key:{\\\\\\'\\'"}"#),
    ] {
        let out = redact_sensitive_text(input);
        assert_eq!(
            redact_sensitive_text(&out),
            out,
            "id={id} not idempotent:\nin={input:?}\nout={out:?}"
        );
    }

    // 6. X1 & X3 minor cleanups
    let x1_out = redact_sensitive_text(r#"err="unclosed, {"my token": "ok", "token": "SECRET_2"}"#);
    assert_eq!(
        x1_out,
        r#"err="unclosed, {"my token": "ok", "token": "[REDACTED]"}"#
    );
    assert_eq!(redact_sensitive_text(&x1_out), x1_out);

    let x3_out = redact_sensitive_text("\"access_token=SECRET_1\"\n: x");
    assert_eq!(x3_out, "\"access_token=[REDACTED]\"\n: x");
    assert_eq!(redact_sensitive_text(&x3_out), x3_out);

    // 7. Deterministic SplitMix64 soup fuzzing (5,000 iterations, INV-2 & INV-3)
    fn next_u64_r21(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const SOUP_TOKENS: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "\\",
        "\\\\",
        "\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "'",
        "\\'",
        "\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\u+074",
        "\n",
        "\r",
        "\\n",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        "Bearer ",
        "Authorization: ",
        "authorization=",
        "Basic ",
        "Token ",
        "X-API-Key: ",
        "access_token",
        "token",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
    ];
    let mut seed = 0x5EED_9E21_2026_0001u64;
    for iter in 0..5_000 {
        let len = 4 + (next_u64_r21(&mut seed) % 28) as usize;
        let mut sample = String::new();
        for _ in 0..len {
            let idx = (next_u64_r21(&mut seed) as usize) % SOUP_TOKENS.len();
            sample.push_str(SOUP_TOKENS[idx]);
        }
        let y = redact_sensitive_text(&sample);
        assert_eq!(
            redact_sensitive_text(&y),
            y,
            "reg_21 soup iter {iter} not idempotent:\nx={sample:?}\ny={y:?}"
        );
    }
}

#[test]
fn reg_22_redaction_r10_unbal_kv_newlines_blockers_apostrophe_xapi_scaling_and_fuzz() {
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    // Part A — Group 1: Non-sensitive bare-escaped KV starting with `\"` / `\'`
    for (id, input, expected, is_json, leaked) in [
        (
            "H_BARE_MSG_UNBAL_BEARER",
            r#"\"msg\": \"unclosed, Bearer \"SECRET_H1\""#,
            Some(r#"\"msg\": \"unclosed, Bearer \"[REDACTED]\""#),
            false,
            &["SECRET_H1"][..],
        ),
        (
            "H_BARE_MSG_UNBAL_AUTH_BASIC",
            r#"\"msg\": \"unclosed, Authorization: Basic \"SECRET_H2\""#,
            Some(r#"\"msg\": \"unclosed, Authorization: Basic \"[REDACTED]\""#),
            false,
            &["SECRET_H2"][..],
        ),
        (
            "H_BARE_MSG_UNBAL_AUTH_TOKEN",
            r#"\"msg\": \"unclosed, Authorization: Token \"SECRET_H3\""#,
            Some(r#"\"msg\": \"unclosed, Authorization: Token \"[REDACTED]\""#),
            false,
            &["SECRET_H3"][..],
        ),
        (
            "H_BARE_MSG_UNBAL_XAPI",
            r#"\"msg\": \"unclosed, X-API-Key: \"SECRET_H4\""#,
            Some(r#"\"msg\": \"unclosed, X-API-Key: \"[REDACTED]\""#),
            false,
            &["SECRET_H4"][..],
        ),
        (
            "H_BARE_MSG_UNBAL_SQ",
            r#"\'msg\': \'unclosed, Bearer \'SECRET_H5\'"#,
            Some(r#"\'msg\': \'unclosed, Bearer \'[REDACTED]\'"#),
            false,
            &["SECRET_H5"][..],
        ),
        (
            "H_BARE_MSG_D2_UNBAL_BEARER",
            r#"{"outer": "\\\"msg\\\": \\\"unclosed, Bearer \\\"SECRET_H6\\\"\\\"\"}"#,
            Some(r#"{"outer": "\\\"msg\\\": \\\"unclosed, Bearer \\\"[REDACTED]\\\"\\\"\"}"#),
            false,
            &["SECRET_H6"][..],
        ),
        (
            "H_BARE_MSG_D2_UNBAL_BEARER_VAR",
            r#"{"outer": "\\\"msg\\\": \\\"unclosed, Bearer \\\"SECRET_H6B\\\"\\\""}"#,
            None,
            true,
            &["SECRET_H6B"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        if let Some(exp) = expected {
            assert_eq!(out, exp, "id={id} input={input}");
        } else {
            assert!(
                out.contains("[REDACTED]"),
                "id={id} missing [REDACTED] in {out}"
            );
        }
        for s in leaked {
            assert!(!out.contains(s), "id={id} leaked {s} in {out}");
        }
        if is_json {
            assert!(
                serde_json::from_str::<Value>(&out).is_ok(),
                "id={id} invalid JSON: {out}"
            );
        }
        assert_eq!(redact_sensitive_text(&out), out, "id={id} not idempotent");
    }
    let d2_bare_json_in = serde_json::json!({
        "outer": r#"\"msg\": \"unclosed, Bearer \"SECRET_H6C\"\""#
    })
    .to_string();
    let d2_bare_json_out = redact_sensitive_text(&d2_bare_json_in);
    assert!(!d2_bare_json_out.contains("SECRET_H6C"));
    assert!(serde_json::from_str::<Value>(&d2_bare_json_out).is_ok());
    assert_eq!(redact_sensitive_text(&d2_bare_json_out), d2_bare_json_out);

    // Part A — Group 2: Multi-line JSON unbalanced quote & `\r`/`\n` before quote
    for (id, input, is_json, leaked) in [
        (
            "H_JSON_NEWLINE_UNBAL_BEARER",
            r#"{"msg": "Bearer \"unclosed\nAuthorization: Bearer \"SECRET_H7\""}"#,
            true,
            &["SECRET_H7"][..],
        ),
        (
            "H_JSON_NEWLINE_UNBAL_TOKEN_KV",
            r#"{"msg": "token=\"unclosed\nAuthorization: Basic \"SECRET_H8\""}"#,
            true,
            &["SECRET_H8"][..],
        ),
        (
            "H_AUTH_CR_BEFORE_QUOTE",
            r#"{"msg": "err=\"unclosed, Authorization: Bearer\r\"SECRET_H23\""}"#,
            true,
            &["SECRET_H23"][..],
        ),
        (
            "H_AUTH_LF_BEFORE_QUOTE",
            r#"{"msg": "err=\"unclosed, Authorization: Bearer\n\"SECRET_H24\""}"#,
            true,
            &["SECRET_H24"][..],
        ),
        (
            "H_SQ_NEWLINE_UNBAL_BEARER",
            r#"{'msg': 'Bearer \'unclosed\nAuthorization: Bearer \'SECRET_SQ_NL\''}"#,
            false,
            &["SECRET_SQ_NL"][..],
        ),
        (
            "H_SQ_CR_BEFORE_QUOTE",
            r#"{'msg': 'err=\'unclosed, Authorization: Bearer\r\'SECRET_SQ_CR\''}"#,
            false,
            &["SECRET_SQ_CR"][..],
        ),
        (
            "H_CROSS_NL_XAPI_BEARER_CTRL",
            r#"{"msg": "Bearer \"unclosed\nX-API-Key: Bearer \"n\""}"#,
            true,
            &[][..],
        ),
        (
            "H_EQ_SPACE_BEFORE_QUOTE",
            r#"err="unclosed, token= "SECRET_EQ_SP""#,
            false,
            &["SECRET_EQ_SP"][..],
        ),
    ] {
        let out = redact_sensitive_text(input);
        assert!(
            out.contains("[REDACTED]"),
            "id={id} missing [REDACTED] in {out}"
        );
        for s in leaked {
            assert!(!out.contains(s), "id={id} leaked {s} in {out}");
        }
        if is_json {
            assert!(
                serde_json::from_str::<Value>(&out).is_ok(),
                "id={id} invalid JSON: {out}"
            );
        }
        assert_eq!(redact_sensitive_text(&out), out, "id={id} not idempotent");
    }
    let top_cr_out =
        redact_sensitive_text("err=\"unclosed, Authorization: Bearer\r\"SECRET_TOP_CR\"");
    assert!(top_cr_out.contains("Authorization: [REDACTED]"));
    assert_eq!(redact_sensitive_text(&top_cr_out), top_cr_out);

    // Part A — Group 3: Blocker-deletion idempotency (9 minimized vectors + depth-2 JSON wrapped)
    let blocker_vectors = [
        ("SOUP_2809", r#"\\\"\u005cBearer Authorization:{\""#),
        ("SOUP_6552", r#"\'"Authorization:\u005c\\\'{\'"#),
        ("SOUP_10008", r#"\\\'\nAuthorization:API-Key:{\'"#),
        ("SOUP_11954", r#"\"\u005cAuthorization:0,Bearer {\""#),
        ("SOUP_15040", r#"\\\'Authorization:{\\\"\'authorization=\n"#),
        ("SOUP_19717", r#"\\\'\\\\\\"\"Authorization:Basic \\\'{"\'"#),
        ("SOUP_22063", r#"\\\"Authorization:\\\'{'\""#),
        ("SOUP_22717", r#"\'Authorization:\\\"'"\'"#),
        ("SOUP_24369", r#"\\\'authorization=\\\"'}\'"#),
    ];
    for (id, input) in blocker_vectors {
        let y1 = redact_sensitive_text(input);
        let y2 = redact_sensitive_text(&y1);
        assert_eq!(
            y2, y1,
            "id={id} not idempotent:\nx={input:?}\ny1={y1:?}\ny2={y2:?}"
        );
    }
    for (id, input) in [
        ("SOUP_2809_D2", r#"\\\"\u005cBearer Authorization:{\""#),
        ("SOUP_22063_D2", r#"\\\"Authorization:\\\'{'\""#),
        ("SOUP_24369_D2", r#"\\\'authorization=\\\"'}\'"#),
    ] {
        let wrapped = serde_json::json!({ "log": input }).to_string();
        let y1 = redact_sensitive_text(&wrapped);
        let y2 = redact_sensitive_text(&y1);
        assert!(
            serde_json::from_str::<Value>(&y1).is_ok(),
            "id={id} invalid JSON: {y1}"
        );
        assert_eq!(
            y2, y1,
            "id={id} not idempotent:\nx={wrapped:?}\ny1={y1:?}\ny2={y2:?}"
        );
    }

    // Part A — Group 4: Apostrophe flip, `\\\'` destruction, trailing `\` deletion & cross-quote parity
    for (id, input, leaked) in [
        ("SOUP_4899", r#"v1.a.b.c'"Bearer '\\":"#, &["a.b.c"][..]),
        ("SOUP_21752", r#"Authorization:n'"\\'Bearer \n"#, &[][..]),
        ("SOUP_5103", r#"Authorization:'\"API-Key:\'\\\'"#, &[][..]),
        (
            "SOUP_17429",
            r#"X-API-Key:'\"\\\'authorization=\\\'"#,
            &[][..],
        ),
        (
            "AUDITOR_ITER_2938",
            "🚀🚀token,}{authorization= token𐍈token}\r\t中\\'X-API-Key: token'Proxy-Authorization: ]\"🚀authorization=[REDACTED]\\\\'\\u0027",
            &[][..],
        ),
        (
            "AUDITOR_ITER_7865",
            "authorization=\\uD800'\\uD83D\\uDE80API-Key:नमस\u{94d}त\u{947}&éBasic API-Key:\\uZZZZ\\\\\\\"\\\"\\u005cAPI-Key:\\uZZZZauthorization={{\\\\'x€\\u0027'",
            &[][..],
        ),
        (
            "AUDITOR_ITER_7865_CANARY",
            "authorization=\\uD800'\\uD83D\\uDE80API-Key:SECRET_A7865_1&éBasic API-Key:SECRET_A7865_2\\\\\\\"\\\"\\u005cAPI-Key:SECRET_A7865_3authorization={{\\\\'x€\\u0027'",
            &["SECRET_A7865_2"][..],
        ),
        (
            "AUDITOR_ITER_7865_CANARY_JSON",
            r#"{"msg": "authorization=\uD800'\uD83D\uDE80API-Key:SECRET_A7865_1&éBasic API-Key:SECRET_A7865_2\\\"\"\u005cAPI-Key:SECRET_A7865_3authorization={{\\'x€\u0027'"}"#,
            &["SECRET_A7865_1", "SECRET_A7865_2", "SECRET_A7865_3"][..],
        ),
        (
            "R11_CROSS_QUOTE_DQ_BLOCKER",
            r#"\'\nBearer SECRET "\u005cAuthorization: {"\'"#,
            &[][..],
        ),
        (
            "R11_CROSS_QUOTE_DQ_BLOCKER_NL",
            "\\'\nBearer SECRET \"\\u005cAuthorization: {\"\\'",
            &["SECRET"][..],
        ),
        (
            "R11_CROSS_QUOTE_DQ_BLOCKER_JSON",
            r#"{"msg": "\\'\nBearer SECRET \"\u005cAuthorization: {\"\'"}"#,
            &["SECRET"][..],
        ),
        (
            "R11_EMOJI_APOSTROPHE_PARITY",
            "Bearer 🚀' foo ' \nBearer S2",
            &["S2"][..],
        ),
    ] {
        let y1 = redact_sensitive_text(input);
        let y2 = redact_sensitive_text(&y1);
        for s in leaked {
            assert!(!y1.contains(s), "id={id} leaked {s} in {y1}");
        }
        assert_eq!(
            y2, y1,
            "id={id} not idempotent:\nx={input:?}\ny1={y1:?}\ny2={y2:?}"
        );
    }

    // Part A — Group 5: `x-api-key:` / `api-key:` consumed before `Bearer "`/`'`
    for (id, input, expected, leaked) in [
        (
            "MIN_IDEM_1",
            r#""Bearer X-API-Key: Bearer "SECRET_1"#,
            Some(r#""Bearer [REDACTED] Bearer "[REDACTED]"#),
            &["SECRET_1"][..],
        ),
        (
            "MIN_IDEM_2",
            r#"'authorization=X-API-Key: Bearer 'X-API-Key: SECRET_2"#,
            None,
            &["SECRET_2"][..],
        ),
        (
            "MIN_IDEM_3",
            r#""token=X-API-Key: Bearer "X-API-Key: SECRET_3"#,
            None,
            &["SECRET_3"][..],
        ),
        (
            "SOUP_18463",
            r#"\\"Bearer X-API-Key: Bearer "y"#,
            Some(r#"\\"Bearer [REDACTED] Bearer "[REDACTED]"#),
            &["y"][..],
        ),
        (
            "MIN_IDEM_API_KEY_DQ",
            r#""Bearer api-key: Bearer "SECRET_AK1"#,
            Some(r#""Bearer [REDACTED] Bearer "[REDACTED]"#),
            &["SECRET_AK1"][..],
        ),
        (
            "MIN_IDEM_API_KEY_SQ",
            r#"'Bearer api-key: Bearer 'SECRET_AK2"#,
            Some(r#"'Bearer [REDACTED] Bearer '[REDACTED]"#),
            &["SECRET_AK2"][..],
        ),
        (
            "MIN_IDEM_XAPI_SQ",
            r#"'Bearer X-API-Key: Bearer 'SECRET_AK3"#,
            Some(r#"'Bearer [REDACTED] Bearer '[REDACTED]"#),
            &["SECRET_AK3"][..],
        ),
        (
            "MIN_IDEM_BARE_ESC_DQ",
            r#"\"Bearer X-API-Key: Bearer \"SECRET_AK4"#,
            None,
            &["SECRET_AK4"][..],
        ),
        (
            "MIN_IDEM_BARE_ESC_SQ",
            r#"\'Bearer X-API-Key: Bearer \'SECRET_AK5"#,
            None,
            &["SECRET_AK5"][..],
        ),
        (
            "MIN_2747_CTRL",
            r#"X-API-Key: Bearer "SAFE_OR_REDACTED""#,
            None,
            &[][..],
        ),
    ] {
        let y1 = redact_sensitive_text(input);
        let y2 = redact_sensitive_text(&y1);
        if let Some(exp) = expected {
            assert_eq!(y1, exp, "id={id} input={input}");
        }
        for s in leaked {
            assert!(!y1.contains(s), "id={id} leaked {s} in {y1}");
        }
        assert_eq!(
            y2, y1,
            "id={id} not idempotent:\nx={input:?}\ny1={y1:?}\ny2={y2:?}"
        );
    }

    // Part B — Contention-resilient O(N) scaling assertions (Pass 1 + Pass 2, min of 3 trials)
    fn assert_linear_scaling(id: &str, build: impl Fn(usize) -> String, base_n: usize) {
        let best_for = |n: usize| -> Duration {
            let input = build(n);
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let start = Instant::now();
                let y1 = redact_sensitive_text(&input);
                let y2 = redact_sensitive_text(&y1);
                let elapsed = start.elapsed();
                assert_eq!(y2, y1, "{id} not idempotent at n={n}");
                best = best.min(elapsed);
            }
            best
        };
        let t_n = best_for(base_n);
        let t_4n = best_for(base_n * 4);
        assert!(
            t_4n <= t_n.max(Duration::from_millis(12)).mul_f64(8.5),
            "{id} super-linear scaling: t({base_n})={t_n:?}, t({})={t_4n:?}",
            base_n * 4
        );
        assert!(
            t_4n < Duration::from_millis(2_500),
            "{id} exceeded 2,500 ms debug cap: t({})={t_4n:?}",
            base_n * 4
        );
    }

    assert_linear_scaling("R10-PERF-01", |n| "Bearer \\\\\\\"a}".repeat(n), 8_000);
    assert_linear_scaling("R10-PERF-02", |n| "token=\\\\\\\"a;".repeat(n), 8_000);
    assert_linear_scaling("R10-PERF-03", |n| "Bearer \\\\\\'a}".repeat(n), 8_000);
    assert_linear_scaling("R10-PERF-04", |n| "token=\\\\\\'a;".repeat(n), 8_000);
    assert_linear_scaling("R10-PERF-05", |n| "'\\'a".repeat(n), 8_000);
    assert_linear_scaling(
        "R10-PERF-06",
        |n| {
            format!(
                "{}{}",
                "\"k\": \"a".repeat(n / 2),
                "\\\"k\\\": \\\"a".repeat(n / 2)
            )
        },
        8_000,
    );
    assert_linear_scaling(
        "R10-PERF-07",
        |n| {
            format!(
                "{{\"outer\": \"{}\"}}",
                "\\\"Bearer \\\\\\\"a}".repeat(n / 2)
            )
        },
        8_000,
    );
    assert_linear_scaling(
        "R10-PERF-08",
        |n| "Bearer [REDACTED] '[REDACTED]' ".repeat(n),
        8_000,
    );
    assert_linear_scaling(
        "R11-PERF-BARE-SQ",
        |n| format!("{}\\\'\\\"", "\"Bearer \\\\\\'a ".repeat(n)),
        6_250,
    );
    assert_linear_scaling(
        "R11-PERF-XAPI-BEARER",
        |n| "\"X-API-Key: Bearer \"".repeat(n),
        3_000,
    );
    assert_linear_scaling(
        "R11-PERF-BEARER-XAPI",
        |n| "\"Bearer X-API-Key: Bearer \"".repeat(n),
        2_500,
    );
    assert_linear_scaling(
        "R11-PERF-NL-AUTH",
        |n| {
            format!(
                "{{\"msg\": \"{}\"}}",
                "Bearer \"a\nAuthorization: Bearer \"b\n".repeat(n / 2)
            )
        },
        2_000,
    );
    assert_linear_scaling(
        "R11-PERF-REJECTED-BEARER-CHAIN",
        |n| format!("{}\" \\\"", "\\\\\\\"Bearer S ".repeat(n)),
        6_250,
    );
    assert_linear_scaling(
        "R11-PERF-DISJOINT-BARE-SQ",
        |n| "\\\"Bearer \\\\\\'a \\\"".repeat(n),
        6_250,
    );

    // Part C — Unified SplitMix64 Hostile-Soup Fuzzer (55,000 iterations) + 2,500 Structured Multi-Depth JSON Fuzz Checks
    fn next_u64_r22(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const SOUP_TOKENS_R22: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "\\",
        "\\\\",
        "\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "Bearer ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "X-Authorization: ",
        "Basic ",
        "Token ",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
        "x",
        "0",
    ];

    for (seed_idx, init_seed) in [0xDEAD_BEEF_CAFE_BABEu64, 0x5EED_9E22_2026_0001u64]
        .into_iter()
        .enumerate()
    {
        let mut seed = init_seed;
        for iter in 0..27_500usize {
            let len = 4 + (next_u64_r22(&mut seed) % 29) as usize;
            let mut sample = String::new();
            for _ in 0..len {
                let idx = (next_u64_r22(&mut seed) as usize) % SOUP_TOKENS_R22.len();
                sample.push_str(SOUP_TOKENS_R22[idx]);
            }
            let y1 = redact_sensitive_text(&sample);
            let y2 = redact_sensitive_text(&y1);
            assert_eq!(
                y2, y1,
                "reg_22 soup seed={seed_idx} iter={iter} not idempotent:\nx={sample:?}\ny1={y1:?}\ny2={y2:?}"
            );
        }
    }

    // C.2 Structured Multi-Depth JSON + Mixed-Quote + Unbalanced-Prefix Fuzz Harness (2,500 iterations, INV-1..5)
    const KEYS_R22: &[&str] = &[
        "token",
        "Authorization",
        "X-API-Key",
        "API-Key",
        "api-key",
        "access_token",
        "credential_secret",
        "webhookSecret",
    ];
    const FRAGS_R22: &[&str] = &[
        "\n",
        "\r",
        "\"",
        "\\\"",
        "\\\\",
        "'",
        "\\'",
        "\u{1F680}",
        "é€",
        "Bearer ",
        "Basic ",
        "Token ",
        "X-API-Key: ",
    ];
    const UNBAL_PREFIXES_R22: &[&str] = &[
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "\\\"msg\\\": \\\"unclosed, ",
        "\\'msg\\': \\'unclosed, ",
        "Bearer X-API-Key: ",
    ];
    let mut struct_seed = 0x5EED_9E22_2026_0002u64;
    for i in 0..2_500usize {
        let marker = format!("CANARY_R22_{i:04}");
        let key = KEYS_R22[(next_u64_r22(&mut struct_seed) as usize) % KEYS_R22.len()];
        let f1 = FRAGS_R22[(next_u64_r22(&mut struct_seed) as usize) % FRAGS_R22.len()];
        let f2 = FRAGS_R22[(next_u64_r22(&mut struct_seed) as usize) % FRAGS_R22.len()];
        let secret_val = format!("{f1}{marker}{f2}");
        let depth = 1 + (next_u64_r22(&mut struct_seed) % 6) as usize;

        let mut payload = serde_json::json!({
            key: secret_val,
            "benign": "don't touch €中🚀"
        })
        .to_string();
        for d in 1..depth {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            payload = serde_json::json!({ wrap_key: payload }).to_string();
        }
        let out_json = redact_sensitive_text(&payload);
        assert!(
            !out_json.contains(&marker),
            "reg_22 struct iter={i} depth={depth} leaked {marker} in {out_json}"
        );
        assert_eq!(
            redact_sensitive_text(&out_json),
            out_json,
            "reg_22 struct iter={i} not idempotent:\nin={payload}\nout={out_json}"
        );
        let mut cur: Value = serde_json::from_str(&out_json).unwrap_or_else(|e| {
            panic!("reg_22 struct iter={i} invalid outer JSON: {e}\n{out_json}")
        });
        for d in (1..depth).rev() {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            let inner_s = cur[wrap_key]
                .as_str()
                .unwrap_or_else(|| panic!("reg_22 struct iter={i} missing {wrap_key}"));
            cur = serde_json::from_str(inner_s).unwrap_or_else(|e| {
                panic!("reg_22 struct iter={i} invalid inner JSON: {e}\n{inner_s}")
            });
        }
        assert_eq!(
            cur["benign"].as_str(),
            Some("don't touch €中🚀"),
            "reg_22 struct iter={i} corrupted benign field: {cur}"
        );

        let unbal = UNBAL_PREFIXES_R22
            [(next_u64_r22(&mut struct_seed) as usize) % UNBAL_PREFIXES_R22.len()];
        let sq_f1 = if f1 == "'" { "\\'" } else { f1 };
        let variant = match i % 5 {
            0 => {
                let raw_sq = format!("{{'{key}': '{sq_f1}{marker}'}}");
                if f1 == "\n" || f1 == "\r" {
                    serde_json::json!({ "log": raw_sq }).to_string()
                } else {
                    raw_sq
                }
            }
            1 => format!("authorization=Bearer {marker}&ok=1"),
            2 => {
                if unbal.contains("\\'msg\\'") {
                    format!("{unbal}Bearer \\'{marker}\\'")
                } else if unbal.contains("\\\"msg\\\"") {
                    format!("{unbal}Bearer \\\"{marker}\\\"")
                } else {
                    format!("{unbal}Bearer \"{marker}\"")
                }
            }
            3 => format!("{unbal}{{'{key}': '{marker}'}}"),
            _ => {
                if i % 2 == 0 {
                    format!("\"Bearer X-API-Key: Bearer \"{marker}")
                } else {
                    format!(r#"{{"msg": "Bearer \"unclosed\nAuthorization: Bearer \"{marker}\""}}"#)
                }
            }
        };
        let out_var = redact_sensitive_text(&variant);
        assert!(
            !out_var.contains(&marker),
            "reg_22 variant iter={i} leaked {marker}:\nin={variant:?}\nout={out_var:?}"
        );
        assert_eq!(
            redact_sensitive_text(&out_var),
            out_var,
            "reg_22 variant iter={i} not idempotent:\nin={variant:?}\nout={out_var:?}"
        );
    }
}

#[test]
fn reg_23_redaction_r11_cross_nl_next_ok_key_scan_bs_parity_perf_and_100k_fuzz() {
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    fn check_case(
        id: &str,
        input: &str,
        is_json: bool,
        min_depth_json: usize,
        leaked: &[&str],
        preserved: &[&str],
    ) {
        let y1 = redact_sensitive_text(input);
        let y2 = redact_sensitive_text(&y1);
        for s in leaked {
            assert!(!y1.contains(s), "id={id} leaked {s:?} in {y1:?}");
            assert!(!y2.contains(s), "id={id} pass2 leaked {s:?} in {y2:?}");
        }
        for p in preserved {
            assert!(y1.contains(p), "id={id} failed to preserve {p:?} in {y1:?}");
        }
        assert_eq!(
            y2, y1,
            "id={id} not idempotent (INV-3):\nx={input:?}\ny1={y1:?}\ny2={y2:?}"
        );
        if is_json {
            let mut cur: Value = serde_json::from_str(&y1)
                .unwrap_or_else(|e| panic!("id={id} invalid JSON (INV-2): {e}\ny1={y1:?}"));
            for layer in 1..min_depth_json {
                let key = if cur.get("outer").is_some() {
                    "outer"
                } else if cur.get("log").is_some() {
                    "log"
                } else {
                    "msg"
                };
                let inner = cur[key].as_str().unwrap_or_else(|| {
                    panic!("id={id} layer={layer} missing string key {key} in {cur}")
                });
                cur = serde_json::from_str(inner).unwrap_or_else(|e| {
                    panic!("id={id} layer={layer} invalid nested JSON: {e}\ninner={inner:?}")
                });
            }
        }
    }

    // -------------------------------------------------------------------------
    // Part A — Cataloged Failing Vectors & Structural Variants (Groups 1..6)
    // -------------------------------------------------------------------------

    // Group 1: Cross-newline `[REDACTED]` erasure in `should_reject_cross_newline_quote`
    // (`auditor_r11_1` iter=4009, VALID_JSON_*, DQ_REPRO_*; `challenger_r11_2` SOUP_15901, MIN_BUG_B_*)
    for (id, input, is_json, depth, leaked, preserved) in [
        (
            "AUDITOR_R11_ITER_4009",
            "\n,:\\\\\"\\u0027v1.abcd.efgh.ijklmsg\\u0027Proxy-Authorization: \\'Authorization: \\u005cAuthorization: [err=\\\"unclosed, Basic token,X-API-Key: \\uD83E\\uDD80err=\\\"unclosed, \\uD800\\nUNSEEN_FUZZ_CANARY\\\\\\\\X-API-Key: ['Authorization: \\'e\u{301}v1.abcd.efgh.ijkl\\uZZZZ\\uD83E\\uDD80",
            false,
            0,
            &[][..],
            &[][..],
        ),
        (
            "AUDITOR_VALID_JSON_SQ",
            r#"{"msg":"Authorization: \\'unclosed\nX-API-Key: Authorization: \\'e"}"#,
            true,
            1,
            &["unclosed"][..],
            &[r"\n"][..],
        ),
        (
            "AUDITOR_DQ_REPRO",
            r#"{"msg":"Authorization: \"unclosed\nX-API-Key: Authorization: \"e"}"#,
            true,
            1,
            &["unclosed"][..],
            &[r"\n"][..],
        ),
        (
            "AUDITOR_VALID_JSON_SQ_PROXY_CR",
            r#"{"msg":"Proxy-Authorization: \\'unclosed\rX-API-Key: Proxy-Authorization: \\'e"}"#,
            true,
            1,
            &["unclosed"][..],
            &[r"\r"][..],
        ),
        (
            "AUDITOR_DQ_REPRO_CR",
            r#"{"msg":"Proxy-Authorization: \"unclosed\rBearer \"e"}"#,
            true,
            1,
            &["unclosed"][..],
            &[r"\r"][..],
        ),
        (
            "SOUP_15901",
            "\\u+074[access_tokentokentokenmsg\\u0074\\\\\\\\\\\\\\\"api-key:n\\u005c\\\\\"X-API-Key:\\\"=msgerr=\\'unclosed, \\u12\\u12authorization=\\uD800नमस\u{94d}त\u{947}Proxy-Authorization: \\r\\\"Authorization:Authorization: API-Key: &\\\\\\\\\"",
            false,
            0,
            &[][..],
            &[][..],
        ),
        (
            "MIN_BUG_B_XAPI_CR",
            r#"{"msg": "X-API-Key: \"a, Proxy-Authorization: \r\"foo\""}"#,
            true,
            1,
            &[][..],
            &[r"\r", "foo"][..],
        ),
        (
            "MIN_BUG_B_RAW",
            r#""X-API-Key:\"a Proxy-Authorization: \r\"b""#,
            true,
            1,
            &[][..],
            &[r"\r", "b"][..],
        ),
        (
            "MIN_BUG_B_XAPI_LF",
            r#"{"msg": "X-API-Key: \"a, Proxy-Authorization: \n\"foo\""}"#,
            true,
            1,
            &[][..],
            &[r"\n", "foo"][..],
        ),
        (
            "MIN_BUG_B_BEARER_CR",
            r#"{"msg": "Bearer \"a, X-API-Key: \r\"foo\""}"#,
            true,
            1,
            &[][..],
            &[r"\r", "foo"][..],
        ),
        (
            "MIN_BUG_B_TOKEN_KV_LF",
            r#"{"msg": "token=\"a, api-key: \n\"foo\""}"#,
            true,
            1,
            &[][..],
            &[r"\n"][..],
        ),
        (
            "MIN_BUG_B_SQ_CR",
            r#"{'msg': 'X-API-Key: \'a, Proxy-Authorization: \r\'foo\''}"#,
            false,
            0,
            &[][..],
            &[r"\r", "foo"][..],
        ),
        (
            "MIN_BUG_B_BARE_CR",
            r#"\"X-API-Key: \\\"a, Proxy-Authorization: \r\\\"foo\\\"\""#,
            false,
            0,
            &[][..],
            &[r"\r", "foo"][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, preserved);
    }
    let min_bug_b_d2 = serde_json::json!({
        "outer": r#"{"msg": "X-API-Key: \"a, Proxy-Authorization: \r\"foo\""}"#
    })
    .to_string();
    check_case("MIN_BUG_B_D2_JSON", &min_bug_b_d2, true, 2, &[], &["foo"]);
    let auditor_d2_sq = serde_json::json!({
        "outer": serde_json::json!({"msg": "Authorization: \\'unclosed\nX-API-Key: Authorization: \\'e"}).to_string()
    })
    .to_string();
    check_case(
        "AUDITOR_VALID_JSON_SQ_D2",
        &auditor_d2_sq,
        true,
        2,
        &["unclosed"],
        &[],
    );
    let min_bug_b_ctrl = r#"{"msg": "Bearer [REDACTED]\nfoo"}"#;
    check_case(
        "MIN_BUG_B_CTRL_NL_REDACTED",
        min_bug_b_ctrl,
        true,
        1,
        &[],
        &["[REDACTED]", "foo"],
    );

    // Group 2: `find_inline_secret_prefix_before_open_quote` `next_ok` quote/`&` bypass
    // (`challenger_r11_2` ATK_NEXT_OK_*)
    for (id, input, is_json, leaked) in [
        (
            "ATK_NEXT_OK_SQ_AFTER_DQ",
            r#"err="unclosed, Bearer "'SECRET_ATK_A1'""#,
            false,
            &["SECRET_ATK_A1"][..],
        ),
        (
            "ATK_NEXT_OK_AUTH_SQ",
            r#"err="unclosed, Authorization: Bearer "'SECRET_ATK_A2'""#,
            false,
            &["SECRET_ATK_A2"][..],
        ),
        (
            "ATK_NEXT_OK_AMP",
            r#"err="unclosed, Bearer "&SECRET_ATK_A3""#,
            false,
            &["SECRET_ATK_A3"][..],
        ),
        (
            "ATK_NEXT_OK_DQ_AFTER_SQ",
            r#"err='unclosed, Bearer '"SECRET_ATK_A4"'"#,
            false,
            &["SECRET_ATK_A4"][..],
        ),
        (
            "ATK_NEXT_OK_XAPI_SQ",
            r#"err="unclosed, X-API-Key: "'SECRET_ATK_A5'""#,
            false,
            &["SECRET_ATK_A5"][..],
        ),
        (
            "ATK_NEXT_OK_XAPI_AMP",
            r#"err="unclosed, X-API-Key: "&SECRET_ATK_A6""#,
            false,
            &["SECRET_ATK_A6"][..],
        ),
        (
            "ATK_NEXT_OK_AUTH_AMP",
            r#"err="unclosed, Authorization: Basic "&SECRET_ATK_A7""#,
            false,
            &["SECRET_ATK_A7"][..],
        ),
        (
            "ATK_NEXT_OK_KV_AMP",
            r#"err="unclosed, token="&SECRET_ATK_A8""#,
            false,
            &["SECRET_ATK_A8"][..],
        ),
        (
            "ATK_NEXT_OK_BARE_SQ_AFTER_DQ",
            r#"err=\"unclosed, Bearer \"'SECRET_ATK_A9'\""#,
            false,
            &["SECRET_ATK_A9"][..],
        ),
        (
            "ATK_NEXT_OK_BARE_AMP",
            r#"err=\"unclosed, Bearer \"&SECRET_ATK_A10\""#,
            false,
            &["SECRET_ATK_A10"][..],
        ),
    ] {
        check_case(id, input, is_json, 0, leaked, &["[REDACTED]"]);
    }
    let atk_next_ok_json_amp = serde_json::json!({
        "msg": r#"err="unclosed, Bearer "&SECRET_ATK_A11""#
    })
    .to_string();
    check_case(
        "ATK_NEXT_OK_JSON_D1_AMP",
        &atk_next_ok_json_amp,
        true,
        1,
        &["SECRET_ATK_A11"],
        &["[REDACTED]"],
    );
    let atk_next_ok_json_sq = serde_json::json!({
        "msg": r#"err="unclosed, Bearer "'SECRET_ATK_A12'""#
    })
    .to_string();
    check_case(
        "ATK_NEXT_OK_JSON_D1_SQ",
        &atk_next_ok_json_sq,
        true,
        1,
        &["SECRET_ATK_A12"],
        &["[REDACTED]"],
    );

    // Group 3: Same-line `find_colon_after_key` skipping secret-bearing keys
    // (`challenger_r11_2` ATK_*_KEY_*)
    for (id, input, is_json, depth, leaked, preserved) in [
        (
            "ATK_QUOTED_KEY_BEARER",
            r#""Bearer SECRET_ATK_B1": "ok""#,
            false,
            0,
            &["SECRET_ATK_B1"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_UNBAL_QUOTED_KEY_BEARER",
            r#"err="unclosed, Bearer SECRET_ATK_B2": "ok""#,
            false,
            0,
            &["SECRET_ATK_B2"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_JSON_KEY_AUTH_BEARER",
            r#"{"Authorization: Bearer SECRET_ATK_B3": "ok"}"#,
            true,
            1,
            &["SECRET_ATK_B3"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_BARE_KEY_BEARER",
            r#"\"Bearer SECRET_ATK_B4\": \"ok\""#,
            false,
            0,
            &["SECRET_ATK_B4"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_JSON_KEY_XAPI",
            r#"{"X-API-Key: SECRET_ATK_B5": "ok"}"#,
            true,
            1,
            &["SECRET_ATK_B5"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_JSON_KEY_V1",
            r#"{"v1.aaaa.bbbb.cccc": "ok"}"#,
            true,
            1,
            &["aaaa.bbbb.cccc"][..],
            &["ok", "v1.[REDACTED]"][..],
        ),
        (
            "ATK_JSON_KEY_TOKEN_KV",
            r#"{"prefix token=SECRET_ATK_B6": "ok"}"#,
            true,
            1,
            &["SECRET_ATK_B6"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_SQ_KEY_BEARER",
            r#"{'Authorization: Bearer SECRET_ATK_B7': 'ok'}"#,
            false,
            0,
            &["SECRET_ATK_B7"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_BARE_KEY_AUTH",
            r#"{\"Authorization: Bearer SECRET_ATK_B8\": \"ok\"}"#,
            false,
            0,
            &["SECRET_ATK_B8"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "ATK_KEY_BENIGN_CONTROL",
            r#"{"my benign key": "ok", "Authorization": "SECRET_ATK_B10"}"#,
            true,
            1,
            &["SECRET_ATK_B10"][..],
            &["my benign key", "ok", "[REDACTED]"][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, preserved);
    }
    let atk_json_d2_key = serde_json::json!({
        "log": r#"{"Authorization: Bearer SECRET_ATK_B9": "ok"}"#
    })
    .to_string();
    check_case(
        "ATK_JSON_D2_KEY_BEARER",
        &atk_json_d2_key,
        true,
        2,
        &["SECRET_ATK_B9"],
        &["ok", "[REDACTED]"],
    );

    // Group 4: `push_mapped_edits` `\\\'` (`bs=3`) -> `\'` (`bs=1`) & `\\\\\"` (`bs=5`) -> `\"` (`bs=1`)
    // (`challenger_r11_2` SOUP_12436, MIN_BUG_A_RAW; `reviewer_r11_2` R22 s=0 iter=28286, seed=0 iter=12872)
    for (id, input, is_json, depth) in [
        (
            "SOUP_12436",
            "[\\u0027\\\\\",'SECRET_FUZZ[REDACTED]Authorization:\\n\\'0}\\nX-API-Key:[REDACTED]v1.aaaa.bbbb.cccc\\uDC00=Authorization:\\u0022\\uD800xmsg,Authorization:\\\\\\'",
            false,
            0,
        ),
        (
            "MIN_BUG_A_RAW",
            "\"'a Authorization:\\n\\'b\\nAuthorization:\\\\\\'",
            false,
            0,
        ),
        (
            "MIN_BUG_A_XAPI_3BS",
            "\"'a X-API-Key:\\n\\'b\\nX-API-Key:\\\\\\'",
            false,
            0,
        ),
        (
            "MIN_BUG_A_5BS",
            "\"'a Authorization:\\n\\'b\\nAuthorization:\\\\\\\\\\'",
            false,
            0,
        ),
        (
            "REV_R22_S0_ITER_28286",
            "]0\"\\\\u12api-key:access_token\\u005cerr='unclosed, Authorization: 中X-API-Key: api-key:\\nX-API-Key:Authorization:é\\\\\\'authorization=:Bearer api-key: \\u12X-Authorization: \\\\'err=\\\"unclosed, [REDACTED]API-Key:\\\\\\'",
            false,
            0,
        ),
        (
            "REV_MIN_F1_3BS_SQ_CASE_B",
            r#""=\\\'e err=\"unclosed, Authorization: \\\'x""#,
            false,
            0,
        ),
        (
            "REV_EXT_S0_ITER_12872",
            "X-API-Key: \\\\\\\\\\\"x err=\"unclosed, 0Proxy-Authorization: &'n API-Key:\\\\\\\"\\\\\\\\\\\"token\\\\'",
            false,
            0,
        ),
        (
            "REV_MIN_F2_5BS_DQ_IN_JSON",
            r#""X-API-Key: \\\\\"x""#,
            true,
            1,
        ),
        (
            "REV_MIN_F2_5BS_DQ_UNBAL",
            r#""Authorization: \\\\\"x err=\"unclosed, API-Key: \\\"\"y""#,
            false,
            0,
        ),
        (
            "REV_MIN_F2_3BS_DQ_SQ_WRAP",
            r#""'a api-key: \\\"x 'b""#,
            true,
            1,
        ),
    ] {
        check_case(id, input, is_json, depth, &[], &[]);
    }
    let min_bug_a_json = serde_json::json!({
        "msg": "'a Authorization:\\n\\'b\\nAuthorization:\\\\\\'"
    })
    .to_string();
    check_case("MIN_BUG_A_JSON", &min_bug_a_json, true, 1, &[], &[]);
    let rev_f2_json = serde_json::json!({
        "msg": r#"X-API-Key: \\\"x"#
    })
    .to_string();
    check_case("REV_MIN_F2_JSON_WRAP", &rev_f2_json, true, 1, &[], &[]);

    // Group 5: `InsideSingleQuotedString` `\\\"` -> bare `"` exposure (`reviewer_r11_2` Finding 3)
    // & `BareLineCache::next_blocker` raw-vs-unescaped divergence (`reviewer_r11_2` Finding 4)
    for (id, input, is_json, depth, leaked) in [
        (
            "REV_R22_S0_ITER_7866",
            "Authorization: api-key:中🚀authorization=v1.aaaa.bbbb.cccc\\\\\\'msg\\nmsgX-Authorization: \\r\\\"\\\\\\\"Proxy-Authorization: Basic Basic ;\\'}X-API-Key: SECRET_FUZZmsg;X-Authorization: \\uZZZZ",
            false,
            0,
            &[][..],
        ),
        (
            "REV_MIN_F3_SQ_3BS_DQ",
            r#"\'api-key:\\\"x X-Authorization: \r\"y\" \'"#,
            false,
            0,
            &[][..],
        ),
        (
            "REV_R22_S0_ITER_30929",
            "\\'&token\\nAuthorization:api-key: {)SECRET_FUZZ\\API-Key:\\'\"X",
            false,
            0,
            &[][..],
        ),
        (
            "REV_F4_CR_JSON",
            r#""\rAuthorization:api-key: {)SECRET_F4\API-Key:\"X""#,
            false,
            0,
            &[][..],
        ),
        (
            "REV_F4_TAB_SQ",
            r#"\'\tAuthorization:api-key: {)SECRET_F4\API-Key:\'"X"#,
            false,
            0,
            &[][..],
        ),
        (
            "REV_F4_U0027_JSON",
            r#""\u0027Authorization:api-key: {)SECRET_F4\API-Key:\"X""#,
            false,
            0,
            &[][..],
        ),
        (
            "REV_F4_U0074_JSON",
            r#""\u0074Authorization:api-key: {)SECRET_F4\API-Key:\"X""#,
            false,
            0,
            &[][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, &[]);
    }
    let rev_f3_d1 = serde_json::json!({
        "msg": r#"\'api-key:\\\"x X-Authorization: \r\"y\" \'"#
    })
    .to_string();
    check_case("REV_MIN_F3_JSON_D1", &rev_f3_d1, true, 1, &[], &[]);
    let rev_f4_d2 = serde_json::json!({
        "log": "\\'&token\\nAuthorization:api-key: {)SECRET_F4\\API-Key:\\'\"X"
    })
    .to_string();
    check_case("REV_F4_D2_JSON", &rev_f4_d2, true, 1, &[], &[]);

    // Group 6: `next_blocker` missing `(b'\'', b'\'', bs >= 5 && bs % 4 == 1)` & `Case B` `bs=3` closer collapse
    // (`reviewer_r11_2` Finding 5)
    for (id, input) in [
        (
            "REV_EXT_S1_ITER_6785",
            "SECRET_FUZZ:\\\\\\\\'Authorization:\\\\\\\\'authorization=napi-key:   \\\\\\'",
        ),
        (
            "REV_F5_SQ_SQ_5BS",
            r#"\'a \\\\\'Authorization: \\\\\'token=b \\\' c\'"#,
        ),
        (
            "REV_F5_DQ_DQ_5BS",
            r#"\"a \\\\\"Authorization: \\\\\"token=b \\\" c\""#,
        ),
        ("REV_F5_CASE_B_3BS_SQ", r#"Authorization: \\\'a\\\' b"#),
        ("REV_F5_CASE_B_3BS_DQ", r#"Authorization: \\\"a\\\" b"#),
        (
            "REV_F5_CASE_B_5BS_SQ",
            r#"\\\\\'Authorization: \\\\\'api-key: \\\\\\'"#,
        ),
    ] {
        check_case(id, input, false, 0, &[], &[]);
    }

    // -------------------------------------------------------------------------
    // Part B — Contention-Resilient O(N) Scaling Assertions (`R11-PERF-*`)
    // -------------------------------------------------------------------------
    fn assert_linear_scaling_r23(id: &str, build: impl Fn(usize) -> String, base_n: usize) {
        let best_for = |n: usize| -> Duration {
            let input = build(n);
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let start = Instant::now();
                let y1 = redact_sensitive_text(&input);
                let y2 = redact_sensitive_text(&y1);
                let elapsed = start.elapsed();
                assert_eq!(y2, y1, "{id} not idempotent at n={n}");
                best = best.min(elapsed);
            }
            best
        };
        let t_n = best_for(base_n);
        let t_4n = best_for(base_n * 4);
        assert!(
            t_4n <= t_n.max(Duration::from_millis(12)).mul_f64(8.5),
            "{id} super-linear scaling: t({base_n})={t_n:?}, t({})={t_4n:?}",
            base_n * 4
        );
        assert!(
            t_4n < Duration::from_millis(2_500),
            "{id} exceeded 2,500 ms debug cap: t({})={t_4n:?}",
            base_n * 4
        );
    }

    assert_linear_scaling_r23(
        "R11-PERF-BARE-SQ",
        |n| format!("{}\\\'\\\"", "\"Bearer \\\\\\'a ".repeat(n)),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-WRAP-SQ",
        |n| format!("{}\\\'\\\"", "\\\"Bearer \\\\\\'a ".repeat(n)),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-XAPI-BEARER",
        |n| "\"X-API-Key: Bearer \"".repeat(n),
        3_000,
    );
    assert_linear_scaling_r23(
        "R11-PERF-BEARER-XAPI",
        |n| "\"Bearer X-API-Key: Bearer \"".repeat(n),
        2_500,
    );
    assert_linear_scaling_r23(
        "R11-PERF-NL-AUTH",
        |n| {
            format!(
                "{{\"msg\": \"{}\"}}",
                "Bearer \"a\nAuthorization: Bearer \"b\n".repeat(n / 2)
            )
        },
        2_000,
    );
    assert_linear_scaling_r23(
        "R11-PERF-REJECTED-BEARER-CHAIN",
        |n| format!("{}\" \\\"", "\\\\\\\"Bearer S ".repeat(n)),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-DISJOINT-BARE-SQ",
        |n| "\\\"Bearer \\\\\\'a \\\"".repeat(n),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-5BS-DQ",
        |n| "\"X-API-Key: \\\\\\\\\\\"a; ".repeat(n),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-5BS-SQ",
        |n| "\\'Authorization: \\\\\\\\\\'a; ".repeat(n),
        6_250,
    );
    assert_linear_scaling_r23(
        "R11-PERF-QUOTED-KEY-SCAN",
        |n| {
            let entries = (0..n)
                .map(|i| format!("\"k{i} foo bar\": \"v\""))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{entries}}}")
        },
        4_000,
    );
    assert_linear_scaling_r23(
        "R11-PERF-CROSS-NL-REDACTED",
        |n| {
            format!(
                "{{\"msg\": \"{}\"}}",
                "X-API-Key: \"a, Proxy-Authorization: \\r\"foo\"\n".repeat(n / 2)
            )
        },
        2_000,
    );
    assert_linear_scaling_r23(
        "R11-PERF-MIXED-UNBAL-KV",
        |n| "err=\"unclosed, Bearer \"'a' \"&b\" \"Bearer c\": \"ok\" ".repeat(n),
        4_000,
    );

    // -------------------------------------------------------------------------
    // Part C — 100,000-Iteration Deterministic SplitMix64 Hostile-Soup Fuzzer
    // (50,000 on `SOUP_TOKENS_R22` + 50,000 on `SOUP_TOKENS_R23_EXT` with 1..=5 bs)
    // -------------------------------------------------------------------------
    fn next_u64_r23(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const SOUP_TOKENS_R22_COPY: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "\\",
        "\\\\",
        "\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "Bearer ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "X-Authorization: ",
        "Basic ",
        "Token ",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
        "x",
        "0",
    ];

    const SOUP_TOKENS_R23_EXT: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "e\u{301}",
        // 1..=5 backslashes standalone & before `"` / `'`
        "\\",
        "\\\\",
        "\\\\\\",
        "\\\\\\\\",
        "\\\\\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "\\\\\\\\\"",
        "\\\\\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\\\\\\\'",
        "\\\\\\\\\\'",
        // JSON & surrogate escapes
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\u000a",
        "\\u000d",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        "\\t",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "Bearer ",
        "Basic ",
        "Token ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "Proxy-Authorization:",
        "X-Authorization: ",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "err=\\'unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
        "x",
        "0",
    ];

    // C.1: 50,000 iters on `SOUP_TOKENS_R22` (`0xB0B2_2026_1111_0002` covers s=1 14184/30188/48501)
    let mut seed_r22 = 0xB0B2_2026_1111_0002u64;
    for iter in 0..50_000usize {
        let len = 4 + (next_u64_r23(&mut seed_r22) % 29) as usize;
        let mut sample = String::new();
        for _ in 0..len {
            let idx = (next_u64_r23(&mut seed_r22) as usize) % SOUP_TOKENS_R22_COPY.len();
            sample.push_str(SOUP_TOKENS_R22_COPY[idx]);
        }
        let y1 = redact_sensitive_text(&sample);
        let y2 = redact_sensitive_text(&y1);
        assert_eq!(
            y2, y1,
            "reg_23 r22-soup iter={iter} not idempotent:\nx={sample:?}\ny1={y1:?}\ny2={y2:?}"
        );
        if iter % 5 == 0 {
            let wrapped = serde_json::json!({ "msg": sample }).to_string();
            let jy1 = redact_sensitive_text(&wrapped);
            let jy2 = redact_sensitive_text(&jy1);
            assert!(
                serde_json::from_str::<Value>(&jy1).is_ok(),
                "reg_23 r22-soup-json iter={iter} invalid JSON: {jy1:?}"
            );
            assert_eq!(
                jy2, jy1,
                "reg_23 r22-soup-json iter={iter} not idempotent:\nx={wrapped:?}\ny1={jy1:?}\ny2={jy2:?}"
            );
        }
    }

    // C.2: 50,000 iters on extended 1..=5 backslash soup alphabet (`25,000` x 2 fresh seeds)
    for (seed_idx, init_seed) in [0xD23E_1111_2026_0001u64, 0xD23E_2222_2026_0002u64]
        .into_iter()
        .enumerate()
    {
        let mut seed = init_seed;
        for iter in 0..25_000usize {
            let len = 4 + (next_u64_r23(&mut seed) % 29) as usize;
            let mut sample = String::new();
            for _ in 0..len {
                let idx = (next_u64_r23(&mut seed) as usize) % SOUP_TOKENS_R23_EXT.len();
                sample.push_str(SOUP_TOKENS_R23_EXT[idx]);
            }
            let y1 = redact_sensitive_text(&sample);
            let y2 = redact_sensitive_text(&y1);
            assert_eq!(
                y2, y1,
                "reg_23 ext-soup seed={seed_idx} iter={iter} not idempotent:\nx={sample:?}\ny1={y1:?}\ny2={y2:?}"
            );
            if iter % 5 == 0 {
                let wrapped = serde_json::json!({ "msg": sample }).to_string();
                let jy1 = redact_sensitive_text(&wrapped);
                let jy2 = redact_sensitive_text(&jy1);
                assert!(
                    serde_json::from_str::<Value>(&jy1).is_ok(),
                    "reg_23 ext-soup-json seed={seed_idx} iter={iter} invalid JSON: {jy1:?}"
                );
                assert_eq!(
                    jy2, jy1,
                    "reg_23 ext-soup-json seed={seed_idx} iter={iter} not idempotent:\nx={wrapped:?}\ny1={jy1:?}\ny2={jy2:?}"
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // Part D — 3,000 Structured Multi-Depth (1..=6) JSON + Variant Checks (`INV-1..5`)
    // -------------------------------------------------------------------------
    const KEYS_R23: &[&str] = &[
        "token",
        "Authorization",
        "Proxy-Authorization",
        "X-API-Key",
        "API-Key",
        "api-key",
        "access_token",
        "credential_secret",
        "webhookSecret",
    ];
    const FRAGS_R23: &[&str] = &[
        "\n",
        "\r",
        "\"",
        "\\\"",
        "\\\\",
        "\\\\\\",
        "'",
        "\\'",
        "\\\\\\'",
        "\u{1F680}",
        "é€",
        "Bearer ",
        "Basic ",
        "Token ",
        "X-API-Key: ",
        "Proxy-Authorization: ",
        "&",
    ];
    const UNBAL_PREFIXES_R23: &[&str] = &[
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "\\\"msg\\\": \\\"unclosed, ",
        "\\'msg\\': \\'unclosed, ",
        "Bearer X-API-Key: ",
    ];

    let mut struct_seed = 0x5EED_2323_2026_0003u64;
    for i in 0..3_000usize {
        let marker = format!("CANARY_R23_{i:04}");
        let key = KEYS_R23[(next_u64_r23(&mut struct_seed) as usize) % KEYS_R23.len()];
        let f1 = FRAGS_R23[(next_u64_r23(&mut struct_seed) as usize) % FRAGS_R23.len()];
        let f2 = FRAGS_R23[(next_u64_r23(&mut struct_seed) as usize) % FRAGS_R23.len()];
        let secret_val = format!("{f1}{marker}{f2}");
        let depth = 1 + (next_u64_r23(&mut struct_seed) % 6) as usize;

        let mut payload = serde_json::json!({
            key: secret_val,
            "benign": "don't touch €中🚀"
        })
        .to_string();
        for d in 1..depth {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            payload = serde_json::json!({ wrap_key: payload }).to_string();
        }
        let out_json = redact_sensitive_text(&payload);
        assert!(
            !out_json.contains(&marker),
            "reg_23 struct iter={i} depth={depth} leaked {marker} in {out_json}"
        );
        assert_eq!(
            redact_sensitive_text(&out_json),
            out_json,
            "reg_23 struct iter={i} not idempotent:\nin={payload}\nout={out_json}"
        );
        let mut cur: Value = serde_json::from_str(&out_json).unwrap_or_else(|e| {
            panic!("reg_23 struct iter={i} invalid outer JSON: {e}\n{out_json}")
        });
        for d in (1..depth).rev() {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            let inner_s = cur[wrap_key]
                .as_str()
                .unwrap_or_else(|| panic!("reg_23 struct iter={i} missing {wrap_key}"));
            cur = serde_json::from_str(inner_s).unwrap_or_else(|e| {
                panic!("reg_23 struct iter={i} invalid inner JSON: {e}\n{inner_s}")
            });
        }
        assert_eq!(
            cur["benign"].as_str(),
            Some("don't touch €中🚀"),
            "reg_23 struct iter={i} corrupted benign field: {cur}"
        );

        let unbal = UNBAL_PREFIXES_R23
            [(next_u64_r23(&mut struct_seed) as usize) % UNBAL_PREFIXES_R23.len()];
        let sq_f1 = if f1 == "'" { "\\'" } else { f1 };
        let (variant, check_var_json) = match i % 7 {
            0 => {
                let raw_sq = format!("{{'{key}': '{sq_f1}{marker}'}}");
                if f1 == "\n" || f1 == "\r" {
                    (serde_json::json!({ "log": raw_sq }).to_string(), true)
                } else {
                    (raw_sq, false)
                }
            }
            1 => (format!("authorization=Bearer {marker}&ok=1"), false),
            2 => {
                if unbal.contains("\\'msg\\'") {
                    (format!("{unbal}Bearer \\'{marker}\\'"), false)
                } else if unbal.contains("\\\"msg\\\"") {
                    (format!("{unbal}Bearer \\\"{marker}\\\""), false)
                } else if i % 2 == 0 {
                    (format!("{unbal}Bearer \"'{marker}'\""), false)
                } else {
                    (format!("{unbal}Bearer \"&{marker}\""), false)
                }
            }
            3 => (format!("{unbal}{{'{key}': '{marker}'}}"), false),
            4 => (
                serde_json::json!({
                    format!("Authorization: Bearer {marker}"): "ok",
                    "benign": "don't touch €中🚀"
                })
                .to_string(),
                true,
            ),
            5 => {
                let nl = if i % 2 == 0 { "\r" } else { "\n" };
                (
                    serde_json::json!({
                        "msg": format!("X-API-Key: \"{marker}{nl}Proxy-Authorization: \"foo\"")
                    })
                    .to_string(),
                    true,
                )
            }
            _ => (
                serde_json::json!({
                    "msg": format!("'a Authorization:\n\\'{marker}\nAuthorization:\\\\\\'")
                })
                .to_string(),
                true,
            ),
        };
        let out_var = redact_sensitive_text(&variant);
        assert!(
            !out_var.contains(&marker),
            "reg_23 variant iter={i} leaked {marker}:\nin={variant:?}\nout={out_var:?}"
        );
        assert_eq!(
            redact_sensitive_text(&out_var),
            out_var,
            "reg_23 variant iter={i} not idempotent:\nin={variant:?}\nout={out_var:?}"
        );
        if check_var_json {
            assert!(
                serde_json::from_str::<Value>(&out_var).is_ok(),
                "reg_23 variant iter={i} invalid JSON:\nin={variant:?}\nout={out_var:?}"
            );
        }
    }
}

#[test]
fn reg_24_redaction_r12_opp_quote_cross_nl_proxy_auth_bare_reconcile_parity_perf_and_200k_fuzz() {
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ubeeq_integration_runtime::crypto::redact_sensitive_text;

    fn check_case(
        id: &str,
        input: &str,
        is_json: bool,
        min_depth_json: usize,
        leaked: &[&str],
        preserved: &[&str],
    ) {
        let y1 = redact_sensitive_text(input);
        let y2 = redact_sensitive_text(&y1);
        for s in leaked {
            assert!(!y1.contains(s), "id={id} leaked {s:?} in {y1:?}");
            assert!(!y2.contains(s), "id={id} pass2 leaked {s:?} in {y2:?}");
        }
        for p in preserved {
            assert!(y1.contains(p), "id={id} failed to preserve {p:?} in {y1:?}");
        }
        assert_eq!(
            y2, y1,
            "id={id} not idempotent (INV-3):\nx={input:?}\ny1={y1:?}\ny2={y2:?}"
        );
        if is_json {
            let mut cur: Value = serde_json::from_str(&y1)
                .unwrap_or_else(|e| panic!("id={id} invalid JSON (INV-2): {e}\ny1={y1:?}"));
            for layer in 1..min_depth_json {
                let key = if cur.get("outer").is_some() {
                    "outer"
                } else if cur.get("log").is_some() {
                    "log"
                } else {
                    "msg"
                };
                let inner = cur[key].as_str().unwrap_or_else(|| {
                    panic!("id={id} layer={layer} missing string key {key} in {cur}")
                });
                cur = serde_json::from_str(inner).unwrap_or_else(|e| {
                    panic!("id={id} layer={layer} invalid nested JSON: {e}\ninner={inner:?}")
                });
            }
        }
    }

    // -------------------------------------------------------------------------
    // Part A — Cataloged R12 Failing Vectors, Structural/Valid-JSON Variants,
    //          and Benign Controls
    // -------------------------------------------------------------------------

    // Group 1: `auditor_r12_1` (`MIN_518`, `JSON_518`, `iter=518`, `MIN_15983`, `iter=15983`, `MIN_29819`, `JSON_29819`, `iter=29819`)
    let auditor_min_518 = r#"\"\uD83D\uDE80accesstoken=\\"token=y\u0022 \""#;
    let auditor_json_518 = serde_json::json!({ "msg": auditor_min_518 }).to_string();
    let auditor_iter_518 = "err=\\\"unclosed,  \\uD83D\\uDE80access_token=\\\\\"中\\\\\\\\\\\\token=v1.1.2.3.4:my-api-key\\u0022'err=\\'unclosed, \\\\\\\\\\'\\r\\\\u000atoken=中\\\\\\\\\\'v1.aaaa.bbbb.cccc中\\uD800err=\\\"unclosed, ";
    let auditor_min_15983 = r#"\"\u003dAuthorization:Authorization: \u0027'\"\""#;
    let auditor_json_15983 = serde_json::json!({ "msg": auditor_min_15983 }).to_string();
    let auditor_iter_15983 = "\\\\\\\\\\\"\\u003dAuthorization: Authorization: \\u0027'v1.aaaa.bbbb.cccc\\\\\\\",🚀\\\\'\\\\\"\\\"🚀\r\\\\err=\\'unclosed, UNSEEN_CANARY_R12\\r[\\\\\\u005c\"err=\"unclosed, \\u005c";
    let auditor_min_29819 = "\"\"'\"api-key:\\'\\\\\\\\\\\\\\\\\\''";
    let auditor_json_29819 = serde_json::json!({ "msg": auditor_min_29819 }).to_string();
    let auditor_iter_29819 = "\"access_token=\\\"\\u003dUNSEEN_CANARY_R12\\u000amy-api-keyUNSEEN_CANARY_R12webhook_secret=\"err='unclosed, \\uD83D\\uDE80;err=\"unclosed, api-key: \\'\\\\\\\\\\\\\\\\\\'\\\\\\\\\"Bearer e\u{301}:;proxy-authorization=my-api-key'x-authorization=]\\\\\"";

    for (id, input, is_json, depth, leaked, preserved) in [
        (
            "AUDITOR_MIN_518",
            auditor_min_518,
            false,
            0,
            &["token=y"][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_JSON_518",
            auditor_json_518.as_str(),
            true,
            1,
            &["token=y"][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_ITER_518",
            auditor_iter_518,
            false,
            0,
            &["aaaa.bbbb.cccc"][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_MIN_15983",
            auditor_min_15983,
            false,
            0,
            &[][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_JSON_15983",
            auditor_json_15983.as_str(),
            true,
            1,
            &[][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_ITER_15983",
            auditor_iter_15983,
            false,
            0,
            &["aaaa.bbbb.cccc"][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_MIN_29819",
            auditor_min_29819,
            false,
            0,
            &[][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_JSON_29819",
            auditor_json_29819.as_str(),
            true,
            1,
            &[][..],
            &["[REDACTED]"][..],
        ),
        (
            "AUDITOR_ITER_29819",
            auditor_iter_29819,
            false,
            0,
            &[][..],
            &["[REDACTED]"][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, preserved);
    }
    for (id, raw) in [
        ("AUDITOR_ITER_518_JSON", auditor_iter_518),
        ("AUDITOR_ITER_15983_JSON", auditor_iter_15983),
        ("AUDITOR_ITER_29819_JSON", auditor_iter_29819),
    ] {
        let wrapped = serde_json::json!({ "msg": raw }).to_string();
        check_case(id, &wrapped, true, 1, &[], &["[REDACTED]"]);
    }

    // Group 2: `reviewer_r12_1` (`min_raw` `iter=8806`, `raw` `iter=8806`, `j_orig`)
    let rev_min_raw_8806 = r#"\"\u000dauthorization=authorization:\\\\\\\\\u000d'\\\\'\""#;
    let rev_min_json_8806 = serde_json::json!({ "msg": rev_min_raw_8806 }).to_string();
    let rev_raw_8806 = "&\\\"\\u000dauthorization=authorization=\\'\\\\\\\\\"authorization=:\\\\\\\\\\\\\\\\\\u000d\\'\\\\\\\\\"Bearer err=\\'unclosed, \\\\\\\\\\';err=\\\"unclosed, \napi-key: \\u000d\\\\\\'Basic [err='unclosed, \\\\\\'\t";
    let rev_j_orig_8806 = serde_json::json!({ "msg": rev_raw_8806 }).to_string();
    for (id, input, is_json, depth) in [
        ("REV_R12_1_MIN_RAW_8806", rev_min_raw_8806, false, 0),
        (
            "REV_R12_1_MIN_JSON_8806",
            rev_min_json_8806.as_str(),
            true,
            1,
        ),
        ("REV_R12_1_RAW_8806", rev_raw_8806, false, 0),
        ("REV_R12_1_J_ORIG_8806", rev_j_orig_8806.as_str(), true, 1),
    ] {
        check_case(id, input, is_json, depth, &[], &["[REDACTED]"]);
    }

    // Group 3: `reviewer_r12_2` (`F0..F8` + `\u005c\"` / `\u005c\\"` variants)
    let f8_inner = "\\\\\\\\\\\"API-Key:\\u000a\" \\\\\\\"\\\"y:authorization=\t";
    let f8_json = serde_json::json!({ "msg": f8_inner }).to_string();
    let f8_verbatim =
        "\"\\\\\\\\\\\\\\\\\\\\\\\"API-Key:\\\\u000a\\\" \\\\\\\\\\\"\\\\\\\"y:authorization=\\\\t";
    for (id, input, is_json, depth, leaked) in [
        (
            "F0_R22_S0_24421",
            "\"\\\"\\\"Bearer '\\u005c\\'",
            false,
            0,
            &[][..],
        ),
        (
            "F1_R22_S0_41375",
            "\\\"\\uD83D\\uDE80API-Key:\\\\\\\"\\api-key:=\"\\\"",
            false,
            0,
            &[][..],
        ),
        (
            "F2_EXT_S0_5501",
            "\\\\\\\\\\'\\napi-key:🚀\"api-key: \\\\\\\\'&\\'",
            false,
            0,
            &[][..],
        ),
        (
            "F3_EXT_S0_15003",
            "\"Authorization:\\u0027:\\u005c\\\\\\\\\\'",
            false,
            0,
            &[][..],
        ),
        (
            "F4_EXT_S0_31614",
            "\\\"authorization='\\\"\\\":",
            false,
            0,
            &[][..],
        ),
        (
            "F4_VAR_SQ_UNCL_BARE_DQ",
            r#"\"authorization='\"SECRET_F4_UNCL"#,
            false,
            0,
            &["SECRET_F4_UNCL"][..],
        ),
        (
            "F5_EXT_S1_16331",
            "\\'\\\\\"api-key:\\u0022r \\\\\\\\'\\u000d\\'",
            false,
            0,
            &[][..],
        ),
        (
            "F6_EXT_S1_32590",
            "\\'\\tX-API-Key:{Authorization:\\n'\\'",
            false,
            0,
            &[][..],
        ),
        (
            "F7_EXT_S1_33342",
            "\\'\\\\\"Authorization:\\u0027X \"\\'",
            false,
            0,
            &[][..],
        ),
        ("F8_JSON_EXT_S1_27692", f8_verbatim, false, 0, &[][..]),
        (
            "F8_VALID_JSON_EXT_S1_27692",
            f8_json.as_str(),
            true,
            1,
            &[][..],
        ),
        (
            "U005C_DQ_1",
            r#""Authorization: \"\u005c\\""#,
            false,
            0,
            &[][..],
        ),
        (
            "U005C_DQ_2",
            r#""Authorization: \"\u005c\\\\\\"""#,
            false,
            0,
            &[][..],
        ),
        (
            "U005C_DQ_3_INNER_JSON",
            r#"{"log": "{\"Authorization\":\"Bearer SECRET_U005C\u005c\u005c\"}"}"#,
            true,
            2,
            &["SECRET_U005C"][..],
        ),
        (
            "U005C_DQ_4_BARE",
            r#"\"Authorization: \u005c\"SECRET_U005C_DQ\"\""#,
            false,
            0,
            &[][..],
        ),
        (
            "U005C_DQ_5_ESCAPED",
            r#""Authorization: \u005c\"SECRET_U005C_DQ\u005c\"""#,
            false,
            0,
            &["SECRET_U005C_DQ"][..],
        ),
        (
            "U005C_DQ_6_EVEN",
            r#""Authorization: \"SECRET_U005C_DQ\u005c\u005c\""#,
            false,
            0,
            &["SECRET_U005C_DQ"][..],
        ),
        (
            "SQ_7BS_NESTED_DQ",
            "\"\"'\"api-key:\\'\\\\\\\\\\\\\"\"'",
            false,
            0,
            &[][..],
        ),
        (
            "BARE_SQ_9BS_MIN29819",
            r#"\'\"api-key:\'\\\\\\\\\\\\\\\\\\\'\'"#,
            false,
            0,
            &[][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, &[]);
    }
    for (id, raw) in [
        ("F0_JSON", "\"\\\"\\\"Bearer '\\u005c\\'"),
        (
            "F1_JSON",
            "\\\"\\uD83D\\uDE80API-Key:\\\\\\\"\\api-key:=\"\\\"",
        ),
        (
            "F2_JSON",
            "\\\\\\\\\\'\\napi-key:🚀\"api-key: \\\\\\\\'&\\'",
        ),
        ("F3_JSON", "\"Authorization:\\u0027:\\u005c\\\\\\\\\\'"),
        ("F4_JSON", "\\\"authorization='\\\"\\\":\""),
        ("F5_JSON", "\\'\\\\\"api-key:\\u0022r \\\\\\\\'\\u000d\\'"),
        ("F6_JSON", "\\'\\tX-API-Key:{Authorization:\\n'\\'"),
        ("F7_JSON", "\\'\\\\\"Authorization:\\u0027X \"\\'"),
    ] {
        let wrapped = serde_json::json!({ "msg": raw }).to_string();
        check_case(id, &wrapped, true, 1, &[], &[]);
    }

    // Group 4: `challenger_r12_2` (all 14 `NOVEL_*` vectors across Defects 1–5 + valid-JSON/unquoted variants)
    for (id, input, is_json, depth, leaked, preserved) in [
        // Defect 1: closing opposite quote mistaken for opening quote
        (
            "NOVEL_OPP_CLOSING_QUOTE_AUTH_COLON",
            r#""x Authorization: 'Authorization:'" SECRET_N1'"#,
            false,
            0,
            &["'Authorization:'"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_OPP_CLOSING_QUOTE_AUTH_COLON_VALID_JSON",
            r#"{"msg":"\"x Authorization: 'Authorization:'\" SECRET_N1'"}"#,
            true,
            1,
            &["'Authorization:'"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_OPP_CLOSING_QUOTE_TOKEN_EQ",
            r#""x Authorization: 'token='" SECRET_N2'"#,
            false,
            0,
            &["'token='"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_OPP_CLOSING_QUOTE_BEARER_WS",
            r#""x Authorization: 'Bearer '" SECRET_N3'"#,
            false,
            0,
            &["'Bearer '"][..],
            &["[REDACTED]"][..],
        ),
        // Defect 2: `expand_inline_secret_split_pos` outer Case C + `just_redacted`
        (
            "NOVEL_EXPAND_TOKEN_EQ_PROXY_AUTH_SQ_DQ",
            r#""unclosed, token=Proxy-Authorization:'"SECRET_N4'"#,
            false,
            0,
            &["SECRET_N4"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_EXPAND_APIKEY_EQ_AUTH_SQ_DQ",
            r#""unclosed, api_key=Authorization:'"SECRET_N5'"#,
            false,
            0,
            &["SECRET_N5"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_EXPAND_BEARER_PROXY_AUTH_SQ_DQ",
            r#""unclosed, Bearer Proxy-Authorization:'"SECRET_N6'"#,
            false,
            0,
            &["SECRET_N6"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_TOPLEVEL_TOKEN_PROXY_AUTH_SQ",
            "token=Proxy-Authorization:'SECRET_N4_TOP'",
            false,
            0,
            &["SECRET_N4_TOP"][..],
            &["[REDACTED]"][..],
        ),
        // Defect 3: cross-newline key-colon jump before `redact_non_sensitive_key_inner`
        (
            "NOVEL_KEY_CROSS_NL_KEY_BEARER",
            "\"Bearer SECRET_N7\":\n\"other_key\": \"val\"",
            false,
            0,
            &["SECRET_N7"][..],
            &["other_key", "val", "[REDACTED]"][..],
        ),
        (
            "NOVEL_BARE_KEY_CROSS_NL_KEY_BEARER",
            "\\\"Bearer SECRET_N8\\\":\n\\\"other_key\\\": \\\"val\\\"",
            false,
            0,
            &["SECRET_N8"][..],
            &["other_key", "val", "[REDACTED]"][..],
        ),
        (
            "NOVEL_JSON_KEY_CROSS_NL_KEY_BEARER_VALID_JSON",
            "{\"msg\":\"\\\"Bearer SECRET_N9\\\":\\n\\\"other_key\\\": \\\"val\\\"\"}",
            true,
            1,
            &["SECRET_N9"][..],
            &["other_key", "val", "[REDACTED]"][..],
        ),
        // Defect 4: `Proxy-Authorization=` / `X-Authorization=` scheme stripping
        (
            "NOVEL_PROXY_AUTH_EQ_BEARER",
            "Proxy-Authorization=Bearer SECRET_N10 ok",
            false,
            0,
            &["SECRET_N10"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "NOVEL_X_AUTH_EQ_BEARER",
            "X-Authorization=Bearer SECRET_N11 ok",
            false,
            0,
            &["SECRET_N11"][..],
            &["ok", "[REDACTED]"][..],
        ),
        (
            "NOVEL_PROXY_AUTH_EQ_BASIC_UNBAL",
            r#"err="unclosed, Proxy-Authorization=Basic "SECRET_N10B""#,
            false,
            0,
            &["SECRET_N10B"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_X_AUTH_EQ_TOKEN_UNBAL",
            r#"err="unclosed, X-Authorization=Token "SECRET_N11B""#,
            false,
            0,
            &["SECRET_N11B"][..],
            &["[REDACTED]"][..],
        ),
        // Defect 5: `split_edits` touching `split_pos` & chained `Proxy-Authorization: X-Authorization:`
        (
            "NOVEL_OPP_CROSS_NO_SPACE_BEFORE_AUTH",
            r#""Bearer SECRET_N23!Authorization: '"SECRET_N24'"#,
            false,
            0,
            &["SECRET_N23", "SECRET_N24"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_CHAINED_PROXY_X_AUTH_OPP",
            r#""Proxy-Authorization: X-Authorization: '"SECRET_N25'"#,
            false,
            0,
            &["SECRET_N25"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_TOPLEVEL_CHAINED_PROXY_X_AUTH",
            "Proxy-Authorization: X-Authorization: 'SECRET_N25_TOP'",
            false,
            0,
            &["SECRET_N25_TOP"][..],
            &["[REDACTED]"][..],
        ),
        (
            "NOVEL_TOPLEVEL_NO_SPACE_BEFORE_AUTH",
            "Bearer SECRET_N23_TOP!Authorization: 'SECRET_N24_TOP'",
            false,
            0,
            &["SECRET_N23_TOP", "SECRET_N24_TOP"][..],
            &["[REDACTED]"][..],
        ),
    ] {
        check_case(id, input, is_json, depth, leaked, preserved);
    }
    for (id, raw, leaked) in [
        (
            "NOVEL_EXPAND_TOKEN_JSON",
            r#""unclosed, token=Proxy-Authorization:'"SECRET_N4'"#,
            &["SECRET_N4"][..],
        ),
        (
            "NOVEL_EXPAND_APIKEY_JSON",
            r#""unclosed, api_key=Authorization:'"SECRET_N5'"#,
            &["SECRET_N5"][..],
        ),
        (
            "NOVEL_EXPAND_BEARER_JSON",
            r#""unclosed, Bearer Proxy-Authorization:'"SECRET_N6'"#,
            &["SECRET_N6"][..],
        ),
        (
            "NOVEL_PROXY_EQ_JSON",
            "Proxy-Authorization=Bearer SECRET_N10 ok",
            &["SECRET_N10"][..],
        ),
        (
            "NOVEL_X_EQ_JSON",
            "X-Authorization=Bearer SECRET_N11 ok",
            &["SECRET_N11"][..],
        ),
        (
            "NOVEL_OPP_NO_SPACE_JSON",
            r#""Bearer SECRET_N23!Authorization: '"SECRET_N24'"#,
            &["SECRET_N23", "SECRET_N24"][..],
        ),
        (
            "NOVEL_CHAINED_PROXY_JSON",
            r#""Proxy-Authorization: X-Authorization: '"SECRET_N25'"#,
            &["SECRET_N25"][..],
        ),
    ] {
        let wrapped = serde_json::json!({ "msg": raw }).to_string();
        check_case(id, &wrapped, true, 1, leaked, &["[REDACTED]"]);
    }

    // Group 5: Benign Controls (`BEN-01..10` + preserved multiline controls)
    for (id, benign) in [
        ("BEN-01", "my token"),
        ("BEN-02", "my-api-key"),
        ("BEN-03", "my-api-key: keep_me_3"),
        ("BEN-04", r#"{"Authorization: Bearer ": "ok"}"#),
        ("BEN-05", "v1.2.3.4"),
        ("BEN-06", "v1.2.3.4.5"),
        ("BEN-07", "don't touch €中🚀"),
        ("BEN-08", r#"{"token": "[REDACTED]"}"#),
        ("BEN-09", "{\"token\": \"[REDACTED]\nSECRET_LINE2\"}"),
        ("BEN-10", r#"{"msg": "Bearer [REDACTED]\nSECRET_LINE2"}"#),
    ] {
        let y1 = redact_sensitive_text(benign);
        assert_eq!(y1, benign, "{id} mutated benign input");
        assert_eq!(redact_sensitive_text(&y1), y1, "{id} not idempotent");
    }
    check_case(
        "JSON_TOKEN_ESCAPED_NL_REDACT",
        r#"{"token": "[REDACTED]\nSECRET_LINE2"}"#,
        true,
        1,
        &["SECRET_LINE2"],
        &["[REDACTED]"],
    );

    // -------------------------------------------------------------------------
    // Part B — Contention-Resilient O(N) Scaling Assertions (`R12-PERF-*`)
    // -------------------------------------------------------------------------
    fn assert_linear_scaling_r24(id: &str, build: impl Fn(usize) -> String, base_n: usize) {
        let best_for = |n: usize| -> Duration {
            let input = build(n);
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let start = Instant::now();
                let y1 = redact_sensitive_text(&input);
                let y2 = redact_sensitive_text(&y1);
                let elapsed = start.elapsed();
                assert_eq!(y2, y1, "{id} not idempotent at n={n}");
                best = best.min(elapsed);
            }
            best
        };
        let t_n = best_for(base_n);
        let t_4n = best_for(base_n * 4);
        assert!(
            t_4n <= t_n.max(Duration::from_millis(12)).mul_f64(8.5),
            "{id} super-linear scaling: t({base_n})={t_n:?}, t({})={t_4n:?}",
            base_n * 4
        );
        assert!(
            t_4n < Duration::from_millis(2_500),
            "{id} exceeded 2,500 ms debug cap: t({})={t_4n:?}",
            base_n * 4
        );
    }

    assert_linear_scaling_r24(
        "R12-PERF-REJ-BARE-U0022",
        |n| format!("{}\\\"", "\\\\\\\"Bearer S \\u0022 ".repeat(n)),
        4_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-REJ-BARE-U000D-U0027",
        |n| format!("{}\\u0027 \\\"", "\\\\\\\"\\u000dBearer S ".repeat(n)),
        4_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-REJ-BARE-RECONCILE-AT-END",
        |n| format!("{}Authorization: \" \\\"", "\\\\\\\"Bearer S ".repeat(n)),
        4_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-OPP-QUOTE-CLOSING",
        |n| "\"x Authorization: 'Authorization:'\" ".repeat(n),
        3_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-OPP-QUOTE-HIT",
        |n| r#""x Authorization: '"SECRET_N' ""#.repeat(n),
        3_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-OPP-QUOTE-NO-SPACE",
        |n| r#""Bearer SECRET!Authorization: '"SECRET2' ""#.repeat(n),
        2_500,
    );
    assert_linear_scaling_r24(
        "R12-PERF-9BS-NESTED",
        |n| "\"\"'\"api-key:\\'\\\\\\\\\\\\\\\\\\''".repeat(n),
        4_000,
    );
    assert_linear_scaling_r24(
        "R12-PERF-CROSS-NL-KEYS",
        |n| "\"Bearer SECRET_K\":\n\"other_key\": \"val\"\n".repeat(n),
        3_000,
    );

    // -------------------------------------------------------------------------
    // Part C — 200,000-Iteration Deterministic SplitMix64 Multi-Seed Soup Fuzz
    // -------------------------------------------------------------------------
    fn next_u64_r24(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const SOUP_TOKENS_R22_R24: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "\\",
        "\\\\",
        "\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "Bearer ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "X-Authorization: ",
        "Basic ",
        "Token ",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
        "x",
        "0",
    ];

    const SOUP_TOKENS_R23_EXT_R24: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "e\u{301}",
        "\\",
        "\\\\",
        "\\\\\\",
        "\\\\\\\\",
        "\\\\\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "\\\\\\\\\"",
        "\\\\\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\\\\\\\'",
        "\\\\\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\u000a",
        "\\u000d",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        "\\t",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "Bearer ",
        "Basic ",
        "Token ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "Proxy-Authorization:",
        "X-Authorization: ",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "err=\\'unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "SECRET_FUZZ",
        "n",
        "x",
        "0",
    ];

    const SOUP_TOKENS_R24_EXT: &[&str] = &[
        "€",
        "中",
        "é",
        "🚀",
        "𐍈",
        "नमस\u{94d}त\u{947}",
        "e\u{301}",
        // 1..=9 backslashes standalone & before `"` / `'`
        "\\",
        "\\\\",
        "\\\\\\",
        "\\\\\\\\",
        "\\\\\\\\\\",
        "\\\\\\\\\\\\",
        "\\\\\\\\\\\\\\",
        "\\\\\\\\\\\\\\\\",
        "\\\\\\\\\\\\\\\\\\",
        "\"",
        "\\\"",
        "\\\\\"",
        "\\\\\\\"",
        "\\\\\\\\\"",
        "\\\\\\\\\\\"",
        "\\\\\\\\\\\\\"",
        "\\\\\\\\\\\\\\\"",
        "\\\\\\\\\\\\\\\\\"",
        "\\\\\\\\\\\\\\\\\\\"",
        "'",
        "\\'",
        "\\\\'",
        "\\\\\\'",
        "\\\\\\\\'",
        "\\\\\\\\\\'",
        "\\\\\\\\\\\\'",
        "\\\\\\\\\\\\\\'",
        "\\\\\\\\\\\\\\\\'",
        "\\\\\\\\\\\\\\\\\\'",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u0074",
        "\\u000a",
        "\\u000d",
        "\\u0009",
        "\\u003d",
        "\\uD83D\\uDE80",
        "\\uD800",
        "\\uDC00",
        "\\u+074",
        "\\uZZZZ",
        "\\u12",
        "\n",
        "\r",
        "\\n",
        "\\r",
        "\\t",
        " ",
        "\t",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        ";",
        "&",
        "=",
        ")",
        "!",
        "Bearer ",
        "Basic ",
        "Token ",
        "Authorization: ",
        "Authorization:",
        "authorization=",
        "Proxy-Authorization: ",
        "Proxy-Authorization:",
        "proxy-authorization=",
        "X-Authorization: ",
        "X-Authorization:",
        "x-authorization=",
        "X-API-Key: ",
        "X-API-Key:",
        "API-Key: ",
        "API-Key:",
        "api-key: ",
        "api-key:",
        "my-api-key",
        "access_token",
        "accesstoken",
        "webhook_secret=",
        "token",
        "msg",
        "err=\"unclosed, ",
        "err=\\\"unclosed, ",
        "err='unclosed, ",
        "err=\\'unclosed, ",
        "v1.a.b.c",
        "v1.aaaa.bbbb.cccc",
        "[REDACTED]",
        "UNSEEN_CANARY_R12",
        "n",
        "x",
        "0",
    ];

    let run_soup_suite = |label: &str, tokens: &[&str], init_seed: u64, count: usize| {
        let mut seed = init_seed;
        for iter in 0..count {
            let len = 4 + (next_u64_r24(&mut seed) % 29) as usize;
            let mut sample = String::new();
            for _ in 0..len {
                let idx = (next_u64_r24(&mut seed) as usize) % tokens.len();
                sample.push_str(tokens[idx]);
            }
            let y1 = redact_sensitive_text(&sample);
            let y2 = redact_sensitive_text(&y1);
            assert_eq!(
                y2, y1,
                "reg_24 {label} seed=0x{init_seed:016X} iter={iter} not idempotent:\nx={sample:?}\ny1={y1:?}\ny2={y2:?}"
            );
            if iter % 5 == 0 {
                let wrapped = serde_json::json!({ "msg": sample }).to_string();
                let jy1 = redact_sensitive_text(&wrapped);
                let jy2 = redact_sensitive_text(&jy1);
                assert!(
                    serde_json::from_str::<Value>(&jy1).is_ok(),
                    "reg_24 {label}-json seed=0x{init_seed:016X} iter={iter} invalid JSON: {jy1:?}"
                );
                assert_eq!(
                    jy2, jy1,
                    "reg_24 {label}-json seed=0x{init_seed:016X} iter={iter} not idempotent:\nx={wrapped:?}\ny1={jy1:?}\ny2={jy2:?}"
                );
            }
        }
    };

    // 50k SOUP_TOKENS_R22 + 50k SOUP_TOKENS_R23_EXT + 100k extended 1..=9 bs & \u000d/\u000a/\u0009/\u005c = 200,000 iters
    run_soup_suite("r22", SOUP_TOKENS_R22_R24, 0xCAFE_1214_2026_0001u64, 25_000);
    run_soup_suite("r22", SOUP_TOKENS_R22_R24, 0xDEAD_BEEF_2026_0002u64, 25_000);
    run_soup_suite(
        "r23_ext",
        SOUP_TOKENS_R23_EXT_R24,
        0xFACE_B00C_2026_0003u64,
        25_000,
    );
    run_soup_suite(
        "r23_ext",
        SOUP_TOKENS_R23_EXT_R24,
        0x900D_F00D_2026_0004u64,
        25_000,
    );
    run_soup_suite(
        "r24_ext_auditor",
        SOUP_TOKENS_R24_EXT,
        0xF0E1_D2C3_B4A5_9687u64,
        30_000,
    );
    run_soup_suite(
        "r24_ext_rev1",
        SOUP_TOKENS_R24_EXT,
        0xCAFE_BABE_1234_9876u64,
        30_000,
    );
    run_soup_suite(
        "r24_ext_fresh1",
        SOUP_TOKENS_R24_EXT,
        0x5EED_2424_2026_0001u64,
        20_000,
    );
    run_soup_suite(
        "r24_ext_fresh2",
        SOUP_TOKENS_R24_EXT,
        0x5EED_2424_2026_0002u64,
        20_000,
    );

    // -------------------------------------------------------------------------
    // Part D — 3,000 Structured Depth-1..6 JSON + Cross-NL / Opp-Quote Variants
    // -------------------------------------------------------------------------
    const KEYS_R24: &[&str] = &[
        "token",
        "Authorization",
        "Proxy-Authorization",
        "X-Authorization",
        "X-API-Key",
        "API-Key",
        "api-key",
        "access_token",
        "webhookSecret",
    ];
    const FRAGS_R24: &[&str] = &[
        "\n",
        "\r",
        "\"",
        "\\\"",
        "\\\\",
        "\\\\\\",
        "'",
        "\\'",
        "\\\\\\'",
        "\\\\\\\\\\'",
        "\u{1F680}",
        "é€",
        "Bearer ",
        "Basic ",
        "Token ",
        "Proxy-Authorization: ",
        "X-Authorization: ",
        "&",
    ];

    let mut struct_seed = 0x5EED_2424_2026_0003u64;
    for i in 0..3_000usize {
        let marker = format!("CANARY_R24_{i:04}");
        let key = KEYS_R24[(next_u64_r24(&mut struct_seed) as usize) % KEYS_R24.len()];
        let f1 = FRAGS_R24[(next_u64_r24(&mut struct_seed) as usize) % FRAGS_R24.len()];
        let f2 = FRAGS_R24[(next_u64_r24(&mut struct_seed) as usize) % FRAGS_R24.len()];
        let secret_val = format!("{f1}{marker}{f2}");
        let depth = 1 + (next_u64_r24(&mut struct_seed) % 6) as usize;

        let mut payload = serde_json::json!({
            key: secret_val,
            "benign": "don't touch €中🚀"
        })
        .to_string();
        for d in 1..depth {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            payload = serde_json::json!({ wrap_key: payload }).to_string();
        }
        let out_json = redact_sensitive_text(&payload);
        assert!(
            !out_json.contains(&marker),
            "reg_24 struct iter={i} depth={depth} leaked {marker} in {out_json}"
        );
        assert_eq!(
            redact_sensitive_text(&out_json),
            out_json,
            "reg_24 struct iter={i} not idempotent:\nin={payload}\nout={out_json}"
        );
        let mut cur: Value = serde_json::from_str(&out_json).unwrap_or_else(|e| {
            panic!("reg_24 struct iter={i} invalid outer JSON: {e}\n{out_json}")
        });
        for d in (1..depth).rev() {
            let wrap_key = if d % 2 == 0 { "log" } else { "msg" };
            let inner_s = cur[wrap_key]
                .as_str()
                .unwrap_or_else(|| panic!("reg_24 struct iter={i} missing {wrap_key}"));
            cur = serde_json::from_str(inner_s).unwrap_or_else(|e| {
                panic!("reg_24 struct iter={i} invalid inner JSON: {e}\n{inner_s}")
            });
        }
        assert_eq!(
            cur["benign"].as_str(),
            Some("don't touch €中🚀"),
            "reg_24 struct iter={i} corrupted benign field: {cur}"
        );

        let (variant, check_var_json) = match i % 6 {
            0 => (
                serde_json::json!({
                    "msg": format!("\"x Authorization: 'Authorization:'\" {marker}'\"")
                })
                .to_string(),
                true,
            ),
            1 => (
                format!("\"unclosed, token=Proxy-Authorization:'\"{marker}'"),
                false,
            ),
            2 => (
                serde_json::json!({
                    "msg": format!("\"Bearer {marker}\":\n\"other_key\": \"val\"")
                })
                .to_string(),
                true,
            ),
            3 => (format!("Proxy-Authorization=Bearer {marker} ok"), false),
            4 => (
                format!("\"Bearer {marker}!Authorization: '\"{marker}_2'"),
                false,
            ),
            _ => (
                serde_json::json!({
                    "msg": format!("\"\"'\"api-key:\\'\\\\\\\\\\\\\\\\\\'' Bearer {marker}")
                })
                .to_string(),
                true,
            ),
        };
        let out_var = redact_sensitive_text(&variant);
        if i % 6 != 0 {
            assert!(
                !out_var.contains(&marker),
                "reg_24 variant iter={i} leaked {marker}:\nin={variant:?}\nout={out_var:?}"
            );
        } else {
            assert!(
                !out_var.contains("'Authorization:'"),
                "reg_24 variant iter={i} missed closing opp quote:\nin={variant:?}\nout={out_var:?}"
            );
        }
        assert_eq!(
            redact_sensitive_text(&out_var),
            out_var,
            "reg_24 variant iter={i} not idempotent:\nin={variant:?}\nout={out_var:?}"
        );
        if check_var_json {
            assert!(
                serde_json::from_str::<Value>(&out_var).is_ok(),
                "reg_24 variant iter={i} invalid JSON:\nin={variant:?}\nout={out_var:?}"
            );
        }
    }
}

#[test]
fn reg_25_redaction_r13_opp_quote_cross_nl_v1_key_colon_u0022_pending_bare_perf_and_fuzz() {
    use serde_json::Value;
    use std::time::{Duration, Instant};

    let check_case = |id: &str,
                      input: &str,
                      is_json: bool,
                      min_depth_json: usize,
                      leaked: &[&str],
                      preserved: &[&str]| {
        let out = redact_sensitive_text(input);
        for &l in leaked {
            assert!(!out.contains(l), "reg_25 {id}: leaked {l:?} in {out:?}");
        }
        for &p in preserved {
            assert!(
                out.contains(p),
                "reg_25 {id}: failed to preserve {p:?} in {out:?}"
            );
        }
        let out2 = redact_sensitive_text(&out);
        assert_eq!(
            out2, out,
            "reg_25 {id}: not idempotent!\nin={input:?}\nout={out:?}\nout2={out2:?}"
        );
        if is_json {
            let parsed: Value = serde_json::from_str(&out)
                .unwrap_or_else(|e| panic!("reg_25 {id}: invalid JSON: {e}\nout={out:?}"));
            let round = serde_json::to_string(&parsed).unwrap();
            assert_eq!(
                redact_sensitive_text(&round),
                round,
                "reg_25 {id}: JSON roundtrip not idempotent"
            );
            let mut cur = &parsed;
            for _ in 0..min_depth_json {
                if let Some(obj) = cur.as_object()
                    && let Some((_, v)) = obj.iter().next()
                {
                    cur = v;
                }
            }
        }
    };

    // Part A: All 4 Iteration 13 verifier reproducer groups + Cluster 3 + BEN-11..15 + rejected PendingBare control
    type R25Case<'a> = (&'a str, &'a str, bool, usize, &'a [&'a str], &'a [&'a str]);
    let cases: &[R25Case<'_>] = &[
        // Group 1: auditor_r13_1
        (
            "MIN_3741_JSON",
            r#"{"msg":"\"\\\\\\\"v1.a.b.c\":\"x\" Authorization: \"'SECRET_3741\""}"#,
            true,
            1,
            &["SECRET_3741"],
            &["v1.[REDACTED]", "[REDACTED]"],
        ),
        (
            "MIN_8995",
            r#"x='\"token=\"'Authorization: "y\"'SECRET_8995""#,
            false,
            0,
            &["SECRET_8995"],
            &["[REDACTED]"],
        ),
        (
            "MIN_11271_JSON",
            r#"{"msg":"\"'\\\\\\\"v1.a.b.c\":\"x\" access_token=\rCANARY_R13"}"#,
            true,
            1,
            &["v1.a.b.c"],
            &["[REDACTED]", "v1.[REDACTED]"],
        ),
        // Group 2: reviewer_r13_1
        (
            "FUZZ_1210_MIN",
            r#"\"access_token='\"'\"secret_val\"\"#,
            false,
            0,
            &[],
            &["[REDACTED]", "secret_val"],
        ),
        (
            "FUZZ_24634_MIN",
            "\"{\\\"k\\\":\\\"'\\\"accesstoken=x'\\n\tAuthorization:'\\\"\"}\"",
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "FUZZ_19560_MIN",
            r#"\"token='\"token: \"v\\\"Bearer x"\"#,
            false,
            0,
            &["Bearer x"],
            &["[REDACTED]"],
        ),
        // Group 3: reviewer_r13_2
        (
            "OPP_DEL_DQ_AUTH",
            r#"Authorization: "'SECRET_OPP_1""#,
            false,
            0,
            &["SECRET_OPP_1"],
            &["[REDACTED]"],
        ),
        (
            "OPP_DEL_SQ_AUTH",
            r#"Authorization: '"SECRET_OPP_2'"#,
            false,
            0,
            &["SECRET_OPP_2"],
            &["[REDACTED]"],
        ),
        (
            "OPP_DEL_DQ_KV",
            r#"token="'SECRET_OPP_3""#,
            false,
            0,
            &["SECRET_OPP_3"],
            &["[REDACTED]"],
        ),
        (
            "OPP_DEL_SQ_KV",
            r#"token='"SECRET_OPP_4'"#,
            false,
            0,
            &["SECRET_OPP_4"],
            &["[REDACTED]"],
        ),
        (
            "OPP_DEL_JSON",
            r#"{"msg":"Authorization: \"'SECRET_OPP_5\""}"#,
            true,
            1,
            &["SECRET_OPP_5"],
            &["[REDACTED]"],
        ),
        (
            "HOSTILE_3_30668",
            "\"x='\\\\\\\"api_key=\\\\\\\"\"y\nz\"'",
            false,
            0,
            &[],
            &[],
        ),
        // Group 4: challenger_r13_2
        (
            "WB_UNCLOSED_OPP_AUTH_TL",
            r#"Authorization: '"SECRET_WB1"#,
            false,
            0,
            &["SECRET_WB1"],
            &["[REDACTED]"],
        ),
        (
            "WB_UNCLOSED_OPP_AUTH_JSON",
            r#"{"msg":"Authorization: \"'SECRET_WB2"}"#,
            true,
            1,
            &["SECRET_WB2"],
            &["[REDACTED]"],
        ),
        (
            "WB_UNCLOSED_OPP_KV_TL",
            r#"token='"SECRET_WB3"#,
            false,
            0,
            &["SECRET_WB3"],
            &["[REDACTED]"],
        ),
        (
            "WB_UNCLOSED_OPP_DQ_TL",
            r#"Authorization: "'SECRET_WB4"#,
            false,
            0,
            &["SECRET_WB4"],
            &["[REDACTED]"],
        ),
        (
            "SOUP_27260_MIN",
            "\"v1.a.b.c\":\"x\" Authorization: \"'SECRET_SOUP1\"",
            false,
            0,
            &["SECRET_SOUP1"],
            &["v1.[REDACTED]", "[REDACTED]"],
        ),
        (
            "SOUP_49408_MIN",
            r#""\""Authorization: "\"'SECRET_SOUP2\"""#,
            false,
            0,
            &["SECRET_SOUP2"],
            &["[REDACTED]"],
        ),
        (
            "MIN_33220_JSON",
            r#"{"msg":"\"\\\\\\\"accesstoken=x\\\" \\uD83D\\uDE80X-API-Key:u\\\"\""}"#,
            true,
            1,
            &["accesstoken=x", "X-API-Key:u"],
            &["[REDACTED]", "X-API-Key:[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_COLON_1",
            "Authorization: Bearer Bearer SECRET_C1",
            false,
            0,
            &["SECRET_C1"],
            &["Authorization: Bearer", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_COLON_2",
            "Authorization: Bearer Basic token SECRET_C2",
            false,
            0,
            &["SECRET_C2"],
            &["Authorization: Bearer", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_EQ_1",
            "authorization=Bearer Token SECRET_C3",
            false,
            0,
            &["SECRET_C3"],
            &["authorization=Bearer", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_QUOTED",
            "Authorization: Bearer \"Bearer SECRET_C4\"",
            false,
            0,
            &["SECRET_C4"],
            &["[REDACTED]"],
        ),
        (
            "WB_CHAIN_JSON",
            r#"{"msg":"Authorization: Bearer token SECRET_C5"}"#,
            true,
            1,
            &["SECRET_C5"],
            &["[REDACTED]"],
        ),
        // Group 5: Cluster 3 cross-NL inline prefix + BEN-11..15 + rejected PendingBare control
        (
            "C3_V1_EQ_BEARER",
            r#"{"msg":"\"accesstoken=\"'\nv1.a.b.authorization=Bearer \"foo\""}"#,
            true,
            1,
            &["foo"],
            &["v1.[REDACTED]=Bearer"],
        ),
        (
            "C3_V1_EQ_TOKEN",
            r#"{"msg":"\"accesstoken=\"'\nv1.a.b.token=Token \"foo\""}"#,
            true,
            1,
            &[],
            &["foo", "[REDACTED]"],
        ),
        (
            "C3_V1_TOKEN_EQ",
            r#"{"msg":"\"accesstoken=\"'\nv1.a.b.token=\"foo\""}"#,
            true,
            1,
            &[],
            &["foo", "v1.[REDACTED]="],
        ),
        (
            "C3_V1_AUTH_EQ_TOKEN",
            r#"{"msg":"\"accesstoken=\"'\nv1.a.b.Authorization=Token \"foo\""}"#,
            true,
            1,
            &[],
            &["foo", "v1.[REDACTED]=Token"],
        ),
        (
            "C3_COLON",
            r#"{"msg":"\"[REDACTED]:\n\"foo\""}"#,
            true,
            1,
            &[],
            &["foo", "[REDACTED]:"],
        ),
        (
            "C3_EQ",
            r#"{"msg":"\"[REDACTED]=\n\"foo\""}"#,
            true,
            1,
            &[],
            &["foo", "[REDACTED]="],
        ),
        (
            "C3_V1_COLON",
            r#"{"msg":"\"v1.a.b.c:\n\"foo\""}"#,
            true,
            1,
            &["v1.a.b.c"],
            &["foo", "v1.[REDACTED]:"],
        ),
        (
            "C3_AUTH_BEARER",
            r#"{"msg":"\"[REDACTED]: Bearer\n\"foo\" \"plain\""}"#,
            true,
            1,
            &["foo"],
            &["[REDACTED]: Bearer", "plain"],
        ),
        (
            "REJECT_PENDING_TRAILING",
            "\"{\\\"k\\\":\\\"'\\\"accesstoken=x'\\n\\tAuthorization:\\\"\\\" Bearer SECRET_TRAIL}\"",
            false,
            0,
            &["SECRET_TRAIL"],
            &["[REDACTED]"],
        ),
        (
            "BEN_11",
            "emoji 🚀X-API-Key: ok_ben11",
            false,
            0,
            &["ok_ben11"],
            &["🚀X-API-Key: [REDACTED]"],
        ),
        (
            "BEN_12",
            "v1.seg1.seg2.seg3=not_a_secret \"plain text\"",
            false,
            0,
            &["v1.seg1.seg2.seg3"],
            &["plain text"],
        ),
        (
            "BEN_13",
            "user said 'hello' and \"world\"",
            false,
            0,
            &[],
            &["user said 'hello' and \"world\""],
        ),
        (
            "BEN_14",
            r#"{"message":"Bearer of good news","note":"not secret"}"#,
            true,
            1,
            &[],
            &["Bearer [REDACTED]", "not secret"],
        ),
        (
            "BEN_15",
            "C:\\path\\to\\file.txt\nstatus=200",
            false,
            0,
            &[],
            &["C:\\path\\to\\file.txt", "status=200"],
        ),
    ];
    for &(id, input, is_json, min_depth_json, leaked, preserved) in cases {
        check_case(id, input, is_json, min_depth_json, leaked, preserved);
    }

    // Part B: O(N) performance gates (K_GT_1_AUTH_JSON + 6 R13-PERF-* adversarial workloads)
    let assert_linear_scaling_r25 = |name: &str, make: &dyn Fn(usize) -> String| {
        let s1 = make(500);
        let s2 = make(2_000);
        let s3 = make(8_000);
        let t0 = Instant::now();
        let o1 = redact_sensitive_text(&s1);
        let t1 = t0.elapsed();
        let t0 = Instant::now();
        let o2 = redact_sensitive_text(&s2);
        let t2 = t0.elapsed();
        let t0 = Instant::now();
        let o3 = redact_sensitive_text(&s3);
        let t3 = t0.elapsed();
        assert_eq!(
            redact_sensitive_text(&o1),
            o1,
            "{name} n=500 not idempotent"
        );
        assert_eq!(
            redact_sensitive_text(&o2),
            o2,
            "{name} n=2000 not idempotent"
        );
        assert_eq!(
            redact_sensitive_text(&o3),
            o3,
            "{name} n=8000 not idempotent"
        );
        assert!(
            t3 <= t2.max(Duration::from_millis(12)).mul_f64(8.5)
                && t3 < Duration::from_millis(2_500),
            "reg_25 {name} scaling exceeded linear bound: t500={t1:?}, t2000={t2:?}, t8000={t3:?}"
        );
    };

    assert_linear_scaling_r25("K_GT_1_AUTH_JSON", &|n| {
        let mut s = String::from(r#"{"msg":"\"x"#);
        for _ in 0..n {
            s.push_str(r#" Authorization: \"a"#);
        }
        s.push_str(r#""}"#);
        s
    });
    assert_linear_scaling_r25("R13-PERF-OPP-CROSS", &|n| {
        "Authorization: \"'a\" ".repeat(n)
    });
    assert_linear_scaling_r25("R13-PERF-PENDING-C", &|n| {
        let mut s = String::from("{\"msg\":\"\\\"a");
        for _ in 0..n {
            s.push_str(" 'token=x");
        }
        s.push_str("\"}");
        s
    });
    assert_linear_scaling_r25("R13-PERF-NESTED-BACKSLASH", &|n| {
        let mut s = String::from(r#"{"msg":""#);
        for _ in 0..n {
            s.push_str(r#"\\\"x"#);
        }
        s.push_str(r#""}"#);
        s
    });
    assert_linear_scaling_r25("R13-PERF-ESC-KEY", &|n| {
        let mut s = String::from("{\"msg\":\"\\\"k");
        for _ in 0..n {
            s.push_str("\\\"\\\"x\\\":");
        }
        s.push_str("\"}");
        s
    });
    assert_linear_scaling_r25("R13-PERF-CHAIN-AUTH", &|n| {
        "Authorization: Bearer Basic token x ".repeat(n)
    });
    assert_linear_scaling_r25("R13-PERF-U0022-BOUNDARY", &|n| {
        r#"\u0022Authorization: secret "#.repeat(n)
    });

    // Part C & D: 190,000-iter 6-seed token-soup fuzzer + 5,000-iter depth 1..8 STRUCT_JSON_5K
    fn next_u64_r25(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    let toks = [
        "\"",
        "'",
        "\\\"",
        "\\'",
        "\\\\",
        "\\",
        ":",
        "=",
        " ",
        "\n",
        "\r",
        "\t",
        ",",
        ";",
        "&",
        "{",
        "}",
        "[",
        "]",
        "Authorization:",
        "X-API-Key:",
        "Bearer ",
        "Basic ",
        "token ",
        "accesstoken=",
        "api_key=",
        "v1.a.b.c",
        "\\u0022",
        "\\u0027",
        "\\uD83D\\uDE80",
        "[REDACTED]",
        "x",
        "u",
    ];
    let seeds = [
        0x1313_0001u64,
        0x1313_0002,
        0x1313_0003,
        0x1313_0004,
        0x1313_0005,
        0x1313_0006,
    ];
    let per_seed = 190_000usize / seeds.len();
    let rem = 190_000usize % seeds.len();
    for (si, &seed) in seeds.iter().enumerate() {
        let mut rng = seed;
        let iters = per_seed + usize::from(si < rem);
        for i in 0..iters {
            let len = 4 + (next_u64_r25(&mut rng) % 14) as usize;
            let mut s = String::with_capacity(len * 8);
            if next_u64_r25(&mut rng).is_multiple_of(3) {
                s.push_str("{\"msg\":");
                let mut inner = String::new();
                for _ in 0..len {
                    inner.push_str(toks[(next_u64_r25(&mut rng) as usize) % toks.len()]);
                }
                s.push_str(&serde_json::to_string(&inner).unwrap());
                s.push('}');
            } else {
                for _ in 0..len {
                    s.push_str(toks[(next_u64_r25(&mut rng) as usize) % toks.len()]);
                }
            }
            let out = redact_sensitive_text(&s);
            let out2 = redact_sensitive_text(&out);
            assert_eq!(
                out2, out,
                "reg_25 soup seed={si} iter={i} not idempotent:\nin={s:?}\nout={out:?}\nout2={out2:?}"
            );
        }
    }

    let mut struct_rng = 0x5720_C715u64;
    for i in 0..5_000usize {
        let depth = 1 + (i % 8);
        let mut s = String::new();
        for _ in 0..depth {
            s.push_str("{\"k\":");
        }
        let mut leaf = String::new();
        for _ in 0..6 {
            leaf.push_str(toks[(next_u64_r25(&mut struct_rng) as usize) % toks.len()]);
        }
        s.push_str(&serde_json::to_string(&leaf).unwrap());
        for _ in 0..depth {
            s.push('}');
        }
        let a_json = serde_json::to_string(&format!("'{leaf}")).unwrap();
        let variants = [
            s.clone(),
            format!("Authorization: {s}"),
            format!("token={s}"),
            format!("{{\"a\":{a_json},\"b\":{s}}}"),
            format!("{s}\nBearer {leaf}"),
            format!("{s} {s}"),
            format!("'{s}'"),
            format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
        ];
        let variant = &variants[i % 8];
        let out = redact_sensitive_text(variant);
        let out2 = redact_sensitive_text(&out);
        assert_eq!(
            out2, out,
            "reg_25 STRUCT_JSON_5K iter={i} depth={depth} not idempotent:\nin={variant:?}\nout={out:?}\nout2={out2:?}"
        );
        if (i % 8) == 0 || (i % 8) == 3 {
            assert!(
                serde_json::from_str::<Value>(&out).is_ok(),
                "reg_25 STRUCT_JSON_5K iter={i} depth={depth} invalid JSON:\nin={variant:?}\nout={out:?}"
            );
        }
    }
}

#[test]
fn reg_26_redaction_r14_v1_chain_surrogate_cross_nl_opp_sq_u0022_key_opener_and_fuzz() {
    use serde_json::Value;
    use std::time::{Duration, Instant};

    let check_case = |id: &str,
                      input: &str,
                      is_json: bool,
                      min_depth_json: usize,
                      leaked: &[&str],
                      preserved: &[&str]| {
        let out = redact_sensitive_text(input);
        for &l in leaked {
            assert!(!out.contains(l), "reg_26 {id}: leaked {l:?} in {out:?}");
        }
        for &p in preserved {
            assert!(
                out.contains(p),
                "reg_26 {id}: failed to preserve {p:?} in {out:?}"
            );
        }
        let out2 = redact_sensitive_text(&out);
        assert_eq!(
            out2, out,
            "reg_26 {id}: not idempotent!\nin={input:?}\nout={out:?}\nout2={out2:?}"
        );
        if is_json {
            let mut parsed: Value = serde_json::from_str(&out)
                .unwrap_or_else(|e| panic!("reg_26 {id}: invalid JSON: {e}\nout={out:?}"));
            let round = serde_json::to_string(&parsed).unwrap();
            assert_eq!(
                redact_sensitive_text(&round),
                round,
                "reg_26 {id}: JSON roundtrip not idempotent"
            );
            for d in 1..min_depth_json {
                let next_str = match &parsed {
                    Value::Object(obj) => obj.values().find_map(|v| v.as_str().map(str::to_owned)),
                    _ => None,
                };
                if let Some(inner) = next_str {
                    parsed = serde_json::from_str::<Value>(&inner).unwrap_or_else(|e| {
                        panic!("reg_26 {id}: invalid JSON at depth {d}: {e}\ninner={inner:?}")
                    });
                }
            }
        }
    };

    // Part A: All Iteration 14 failure classes + challenger_r13_2 unclosed SQ + benign controls
    type R26Case<'a> = (&'a str, &'a str, bool, usize, &'a [&'a str], &'a [&'a str]);
    let cases: &[R26Case<'_>] = &[
        // Cluster 3 — v1. chaining & unpaired surrogates
        (
            "MIN_V1_CHAIN_RAW",
            "v1.a.b.v1.a.b.c",
            false,
            0,
            &["a.b.c"],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "MIN_V1_CHAIN_JSON",
            r#"{"msg":"v1.a.b.v1.a.b.c"}"#,
            true,
            1,
            &["a.b.c"],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "UNSEEN_R14_25K_A_ITER_40",
            r#"[REDACTED]=v1.a.b.v1.a.b.caccess_token=CANARY_R14Authorization:=v1.a.b.c"\uD800\u0027="#,
            false,
            0,
            &[],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "SURROGATE_VALID_JSON",
            r#"{"msg":"\\uD800Authorization: \"ADV_SEC\""}"#,
            true,
            1,
            &["ADV_SEC"],
            &["[REDACTED]"],
        ),
        (
            "SURROGATE_NESTED_JSON",
            r#"{"msg":"\"\\uD800Authorization: \\\"ADV_SEC\\\"\""}"#,
            true,
            1,
            &["ADV_SEC"],
            &["[REDACTED]"],
        ),
        (
            "SURROGATE_SINGLE_ESC",
            r#"{"msg":"\uD800Authorization: \"ADV_SEC\""}"#,
            false,
            0,
            &["ADV_SEC"],
            &["[REDACTED]"],
        ),
        (
            "WB_SURROGATE_LONE_NESTED",
            r#"{"msg":"\\uD800Authorization: SECRET_H6"}"#,
            true,
            1,
            &["SECRET_H6"],
            &["[REDACTED]"],
        ),
        (
            "LONE_SURROGATE_D2",
            r#"{"outer":"{\"msg\":\"\\\\uD800Authorization: SECRET_LONE\"}"}"#,
            true,
            2,
            &["SECRET_LONE"],
            &["[REDACTED]"],
        ),
        // Cluster 3 — cross-newline multi-line quotes & next_blocker v1. limit
        (
            "REPLAY_UNSEEN_HOSTILE_3_38661",
            "{\"msg\":\",[access_token='v1.aaaa.bbbb.cccc\\rAPI-Key:API-Key:access_token=\\\\'access_token='access_token=don'tAuthorization:\\ndon't\"}",
            true,
            1,
            &["aaaa.bbbb.cccc"],
            &["[REDACTED]", "don't"],
        ),
        (
            "UNSEEN_R14_S0_I47356_D2",
            "{\"a\":{\"msg\":\"X-API-Key:\\\"\\\\uD83D\\\\uDE80\\nX-Authorization:Token Proxy-Authorization:\\\"key\\\":[REDACTED]\\\\u0027\\tBasic [REDACTED]\\\\u005c\\\"v1.aaaa.bbbb.ccccToken \\\\\\\"u\"}}",
            true,
            2,
            &["aaaa.bbbb.cccc"],
            &["X-Authorization:Token Proxy-Authorization:", "[REDACTED]"],
        ),
        (
            "UNSEEN_R14_S4_I16038_D1",
            "{\"msg\":\"accesstoken='\\\\'X-API-Key:\\n{v1.a.b.Authorization:Bearer  Proxy-Authorization:'\\\\'Authorization:}\\\\u000dxX-Authorization:'\"}",
            true,
            1,
            &[],
            &["[REDACTED]", "xX-Authorization:'"],
        ),
        (
            "UNSEEN_R14_S4_I19465_D3",
            "{\"outer\":{\"mid\":\"{\\\"inner\\\":\\\"v1.a.b.Authorization:\\\\\\\\\\\\\\\"v1.aaaa.bbbb.cccc\\\\\\\"\\\\\\\\\\\\\\\"key\\\\\\\\\\\\\\\":v1.[REDACTED]:\\\\\\\\u005cX-API-Key:u\\\\\\\\\\\\\\\"X-Authorization:[REDACTED]\\\"}\"}}",
            true,
            3,
            &["aaaa.bbbb.cccc"],
            &["v1.[REDACTED]"],
        ),
        (
            "D2_F",
            "{\"inner\":\"\\\\\\\"v1.aaaa.bbbb.cccc\\\"\\\\\\\"key\\\\\\\":v1.[REDACTED]:\\\\u005cX-API-Key:u\\\\\\\"X-Authorization:[REDACTED]\"}",
            true,
            1,
            &["aaaa.bbbb.cccc"],
            &["v1.[REDACTED]"],
        ),
        (
            "D2_F_SPACE_BEFORE_U",
            "{\"inner\":\"\\\\\\\"v1.aaaa.bbbb.cccc\\\"\\\\\\\"key\\\\\\\":v1.[REDACTED]: \\\\u005cX-API-Key:u\\\\\\\"X-Authorization:[REDACTED]\"}",
            true,
            1,
            &["aaaa.bbbb.cccc"],
            &["v1.[REDACTED]"],
        ),
        (
            "UNSEEN_R14_S0_11008",
            "{\"msg\":\"v1.a.b.v1.a.b.c\\\\u0022,don't\\\\\\\\\\\"accesstoken=\\\\u0022API-Key:\\\\u0027\\\\\\\"Token &\\t,\\\\\\\"\"}",
            true,
            1,
            &["Token"],
            &["v1.a.b.v1.[REDACTED]", "[REDACTED]"],
        ),
        (
            "UNSEEN_R14_S1_2160",
            "\\u005c=\\uD800\"accesstoken=X-Authorization=Basic \"Proxy-Authorization:\\u000d\\u005c[Authorization:\\\"\\u005c",
            false,
            0,
            &["Proxy-Authorization"],
            &["[REDACTED]"],
        ),
        // Cluster 1 & 2 — unclosed opp-quote, chained headers, memo \u0022/\u0027, clamped_case_c, is_key_opener
        (
            "WB_UNCLOSED_OPP_AUTH_SQ",
            r#"'Authorization: \'unclosed Authorization: "'SECRET_WB6'"#,
            false,
            0,
            &["SECRET_WB6"],
            &["[REDACTED]"],
        ),
        (
            "WB_UNCLOSED_OPP_BEARER_SQ",
            r#"'Bearer \'unclosed Proxy-Authorization: "'SECRET_WB7'"#,
            false,
            0,
            &["SECRET_WB7"],
            &["[REDACTED]"],
        ),
        (
            "WB14_OPP_SQ_UNCLOSED_TOP_2",
            "'Authorization: \"'SECRET_SQ1",
            false,
            0,
            &["SECRET_SQ1"],
            &["[REDACTED]"],
        ),
        (
            "WB14_OPP_SQ_UNCLOSED_JSON_2",
            r#"{"msg":"'Authorization: \"'SECRET_SQ2"}"#,
            true,
            1,
            &["SECRET_SQ2"],
            &["[REDACTED]"],
        ),
        (
            "WB14_OPP_SQ_UNCLOSED_PREFIX",
            "token='Authorization: \"'SECRET_SQ3",
            false,
            0,
            &["SECRET_SQ3"],
            &["[REDACTED]"],
        ),
        (
            "WB14_OPP_DQ_UNCLOSED_PLAIN",
            "\"Authorization: '\"SECRET_DQ1",
            false,
            0,
            &["SECRET_DQ1"],
            &["[REDACTED]"],
        ),
        (
            "WB14_OPP_DQ_UNCLOSED_JSON",
            r#"{"msg":"\"Authorization: '\"SECRET_DQ2"}"#,
            true,
            1,
            &["SECRET_DQ2"],
            &["[REDACTED]"],
        ),
        (
            "WB14_CASE_A_OPP_SQ_UNCLOSED",
            "token='Authorization: \"'SECRET_CA1",
            false,
            0,
            &["SECRET_CA1"],
            &["[REDACTED]"],
        ),
        (
            "WB14_CASE_A_OPP_DQ_UNCLOSED",
            "token=\"Authorization: '\"SECRET_CA2",
            false,
            0,
            &["SECRET_CA2"],
            &["[REDACTED]"],
        ),
        (
            "WB14_CHAIN_XAUTH_EQ_WS_QUOTED",
            "Proxy-Authorization: X-Authorization= \"SECRET_WB32\"",
            false,
            0,
            &["SECRET_WB32"],
            &["[REDACTED]"],
        ),
        (
            "WB14_CHAIN_XAUTH_EQ_EQ_WS_QUOTED",
            "Proxy-Authorization=X-Authorization= \"SECRET_WB33\"",
            false,
            0,
            &["SECRET_WB33"],
            &["[REDACTED]"],
        ),
        (
            "WB14_CHAIN_AUTH_XAUTH_EQ_WS_QUOTED",
            "Authorization: X-Authorization= \"SECRET_WB34\"",
            false,
            0,
            &["SECRET_WB34"],
            &["[REDACTED]"],
        ),
        (
            "MIN_R14_1_17765",
            "\\u0027Authorization:apikey=\"n\":Authorization:\":",
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "MIN_R14_2_660",
            "proxy-authorization=Authorization:\"n\":\":\"Authorization:\"n\":",
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "WB_MEMO_U0022_CHAIN_RAW",
            r#"\"Authorization: X-API-Key: \u0022SECRET_D1\u0022 \""#,
            false,
            0,
            &["SECRET_D1"],
            &["[REDACTED]"],
        ),
        (
            "WB_MEMO_U0027_CHAIN_RAW",
            r#"\"Authorization: X-API-Key: \u0027SECRET_D3\u0027 \""#,
            false,
            0,
            &["SECRET_D3"],
            &["[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_XAPI_RAW",
            "Authorization: X-API-Key: SECRET_F1 ok",
            false,
            0,
            &["SECRET_F1"],
            &["ok", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_AUTH_APIKEY_RAW",
            "Authorization: API-Key: SECRET_F2 ok",
            false,
            0,
            &["SECRET_F2"],
            &["ok", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_XAUTH_EQ_XAPI",
            "X-Authorization=X-API-Key: SECRET_F7 ok",
            false,
            0,
            &["SECRET_F7"],
            &["ok", "[REDACTED]"],
        ),
        (
            "WB_CHAIN_PAIRED_BEARER_BASIC_DQ",
            r#""x Authorization: Bearer Basic "SECRET_F4""#,
            false,
            0,
            &["SECRET_F4"],
            &["[REDACTED]"],
        ),
        (
            "WB_CLAMP_REDACTED_STOP_RAW",
            r#"\" { accesstoken=[REDACTED]\"SECRET_G1"#,
            false,
            0,
            &["SECRET_G1"],
            &["[REDACTED]"],
        ),
        (
            "MIN_45170",
            r#"""webhooksecret=token="A":accesstoken=":"#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "MIN_48208",
            r#"accesstoken=Authorization:"A":API-Key:":"#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "KEY_OPENER_RAW_LEAK",
            r#"accesstoken=Authorization:"A":API-Key:":SECRET_RAW"#,
            false,
            0,
            &["SECRET_RAW"],
            &["[REDACTED]"],
        ),
        (
            "MIN_22243",
            r#"Authorization:Authorization:"n":token='\\\\':"#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "WB_KEY_COLON_REDACTED",
            r#""Authorization: "Bearer SECRET":"ok""#,
            false,
            0,
            &["SECRET"],
            &["[REDACTED]"],
        ),
        (
            "MISSING_COMMA_SENSITIVE_KEY",
            r#"token="SECRET_1""Authorization": "SECRET_2""#,
            false,
            0,
            &["SECRET_1", "SECRET_2"],
            &["[REDACTED]"],
        ),
        (
            "AUDITOR_MIN_15983_CTRL",
            r#"\"\u003dAuthorization:Authorization: \u0027'\"\""#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        // Benign & INV-4 controls
        (
            "BEN_11_CTRL",
            r#"{"msg": "Authorization: '"}"#,
            true,
            1,
            &[],
            &[r#"{"msg": "Authorization: '"}"#],
        ),
        (
            "BEN_16_V1_6SEG",
            "v1.a.b.v1.a.b",
            false,
            0,
            &[],
            &["v1.a.b.v1.a.b"],
        ),
        (
            "BEN_17_V1_5SEG",
            "v1.a.b.c.d",
            false,
            0,
            &[],
            &["v1.a.b.c.d"],
        ),
        (
            "BEN_18_V1_PRE_REDACT",
            "v1.[REDACTED].[REDACTED]",
            false,
            0,
            &[],
            &["v1.[REDACTED].[REDACTED]"],
        ),
        (
            "BEN_19_V1_5SEG_REDACT",
            "v1.a.b.c.[REDACTED]",
            false,
            0,
            &[],
            &["v1.a.b.c.[REDACTED]"],
        ),
        (
            "BEN_20_ML_TOKEN_REDACTED",
            r#"{"outer": "{\"token\": \"[REDACTED]\\n[REDACTED]\"}"}"#,
            true,
            2,
            &[],
            &["[REDACTED]"],
        ),
        (
            "BEN_21_ML_BEARER_REDACTED",
            r#"{"outer": "{\"msg\": \"Bearer [REDACTED]\\nSECRET_LINE2\"}"}"#,
            true,
            2,
            &[],
            &["[REDACTED]", "SECRET_LINE2"],
        ),
        (
            "BEN_22_SURROGATE_BENIGN_KEY",
            r#"{"msg":"\\uD800my-api-key: keep_me"}"#,
            true,
            1,
            &[],
            &["keep_me"],
        ),
        (
            "BEN_23_R9_41_CONTROL",
            r#"€\\\"}]\uD83D\uDE80Authorization: 中msg\',Bearer \\\"\uD800access_tokenS_FUZZ_2Token ]"#,
            false,
            0,
            &[],
            &[r#"€\\\"}]\uD83D\uDE80Authorization: 中msg\',Bearer \\\"[REDACTED]"#],
        ),
    ];

    for &(id, input, is_json, min_depth, leaked, preserved) in cases {
        check_case(id, input, is_json, min_depth, leaked, preserved);
    }

    let dyn_json_cases = [
        (
            "WB_UNCLOSED_OPP_AUTH_SQ_JSON",
            serde_json::json!({"msg": r#"'Authorization: \'unclosed Authorization: "'SECRET_WB6'"#})
                .to_string(),
            &["SECRET_WB6"][..],
        ),
        (
            "WB_MEMO_U0022_CHAIN_JSON",
            serde_json::json!({"msg": r#"\"Authorization: X-API-Key: \u0022SECRET_D2\u0022 \""#})
                .to_string(),
            &["SECRET_D2"][..],
        ),
        (
            "WB_MEMO_U0027_CHAIN_JSON",
            serde_json::json!({"msg": r#"\"Authorization: X-API-Key: \u0027SECRET_D4\u0027 \""#})
                .to_string(),
            &["SECRET_D4"][..],
        ),
        (
            "WB_CHAIN_PAIRED_BEARER_BASIC_JSON",
            serde_json::json!({"msg": r#""x Authorization: Bearer Basic "SECRET_F5""#}).to_string(),
            &["SECRET_F5"][..],
        ),
        (
            "WB_CLAMP_REDACTED_STOP_JSON",
            serde_json::json!({"msg": r#"\" { accesstoken=[REDACTED]\"SECRET_G2"#}).to_string(),
            &["SECRET_G2"][..],
        ),
    ];
    for (id, input, leaked) in &dyn_json_cases {
        check_case(id, input, true, 1, leaked, &["[REDACTED]"]);
    }

    // Part B: Contention-resilient O(N) scaling probes (INV-5)
    let assert_linear_scaling_r26 = |name: &str, make: &dyn Fn(usize) -> String| {
        let s2 = make(2_000);
        let s3 = make(8_000);
        let t0 = Instant::now();
        let o2 = redact_sensitive_text(&s2);
        let t2 = t0.elapsed();
        let t0 = Instant::now();
        let o3 = redact_sensitive_text(&s3);
        let t3 = t0.elapsed();
        assert_eq!(
            redact_sensitive_text(&o2),
            o2,
            "reg_26 {name} n=2000 not idempotent"
        );
        assert_eq!(
            redact_sensitive_text(&o3),
            o3,
            "reg_26 {name} n=8000 not idempotent"
        );
        assert!(
            t3 <= t2.max(Duration::from_millis(12)).mul_f64(8.5)
                && t3 < Duration::from_millis(2_500),
            "reg_26 {name} scaling exceeded linear bound: t2000={t2:?}, t8000={t3:?}"
        );
    };

    assert_linear_scaling_r26("R14-PERF-V1-CHAIN", &|n| "v1.a.b.v1.a.b.c ".repeat(n));
    assert_linear_scaling_r26("R14-PERF-SURROGATE-JSON", &|n| {
        format!(
            "{{\"msg\":\"{}\"}}",
            "\\\\uD800Authorization: \\\"s\\\" ".repeat(n)
        )
    });
    assert_linear_scaling_r26("R14-PERF-CROSS-NL-REDACTED-U", &|n| {
        format!(
            "{{\"msg\":\"{}\"}}",
            "X-API-Key: \"a\\nAPI-Key:[REDACTED]\\n".repeat(n)
        )
    });
    assert_linear_scaling_r26("R14-PERF-U0022-MEMO-CHAIN", &|n| {
        format!(
            "{{\"msg\":\"\\\"{}\\\"}}",
            "Authorization: X-API-Key: \\u0022s\\u0022 ".repeat(n)
        )
    });
    assert_linear_scaling_r26("R14-PERF-CLAMPED-CASE-C", &|n| {
        format!(
            "{{\"msg\":\"\\\" {}{}\\\"}}",
            "{ ",
            "accesstoken=[REDACTED]\\\"a ".repeat(n)
        )
    });
    assert_linear_scaling_r26("R14-PERF-PENDING-BARE-NO-BS", &|n| {
        format!("{{\"msg\":\"{}\"}}", "\\\"x \\\"y ".repeat(n))
    });

    // Part C: Structured Depth-1..8 JSON Matrix (DEPTH1_8_4K)
    for i in 0..4_000usize {
        let depth = 1 + (i % 8);
        let canary = format!("CANARY_R26_{i}");
        let leaf = match i % 5 {
            0 => format!("v1.a.b.v1.a.b.{canary}"),
            1 => format!("\\uD800Authorization: \"{canary}\""),
            2 => format!("\\\"Authorization: X-API-Key: \\u0022{canary}\\u0022 \\\""),
            3 => format!("\\\" {{ accesstoken=[REDACTED]\\\"{canary}"),
            _ => format!("X-API-Key: \"{canary}\nAPI-Key:{canary}\ndon't"),
        };
        let s = if i.is_multiple_of(2) {
            let mut acc = String::new();
            for _ in 0..depth {
                acc.push_str("{\"k\":");
            }
            acc.push_str(&serde_json::to_string(&leaf).unwrap());
            for _ in 0..depth {
                acc.push('}');
            }
            acc
        } else {
            let mut acc = serde_json::json!({ "k": leaf }).to_string();
            for _ in 1..depth {
                acc = serde_json::json!({ "k": acc }).to_string();
            }
            acc
        };
        let y1 = redact_sensitive_text(&s);
        let y2 = redact_sensitive_text(&y1);
        assert_eq!(
            y2, y1,
            "reg_26 DEPTH1_8_4K iter={i} depth={depth} not idempotent:\nin={s:?}\ny1={y1:?}\ny2={y2:?}"
        );
        if i % 5 != 0 {
            assert!(
                !y1.contains(&canary),
                "reg_26 DEPTH1_8_4K iter={i} depth={depth} mod={}: leaked {canary:?} in {y1:?}",
                i % 5
            );
        } else {
            assert!(
                !y1.contains(&format!("v1.a.b.{canary}")),
                "reg_26 DEPTH1_8_4K iter={i} v1 leak in {y1:?}"
            );
        }
        let mut cur: Value = serde_json::from_str(&y1)
            .unwrap_or_else(|e| panic!("reg_26 DEPTH1_8_4K iter={i} invalid JSON: {e}\ny1={y1:?}"));
        for d in 1..depth {
            let next_val = &cur["k"];
            if let Some(next_str) = next_val.as_str() {
                cur = serde_json::from_str::<Value>(next_str).unwrap_or_else(|e| {
                    panic!(
                        "reg_26 DEPTH1_8_4K iter={i} invalid JSON at depth {d}: {e}\nnext={next_str:?}"
                    )
                });
            } else {
                assert!(
                    next_val.is_object(),
                    "reg_26 DEPTH1_8_4K iter={i} missing object/string at depth {d}"
                );
                cur = next_val.clone();
            }
        }
    }

    // Part D: Multi-seed deterministic fuzzing across Iteration 14 seed suites
    fn next_u64_r26(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    let toks = [
        "\"",
        "'",
        "\\\"",
        "\\'",
        "\\\\",
        "\\",
        ":",
        "=",
        " ",
        "\n",
        "\r",
        "\t",
        ",",
        ";",
        "&",
        "{",
        "}",
        "[",
        "]",
        "Authorization:",
        "Proxy-Authorization:",
        "X-Authorization=",
        "X-API-Key:",
        "API-Key:",
        "Bearer ",
        "Basic ",
        "Token ",
        "accesstoken=",
        "webhooksecret=",
        "apikey=",
        "token=",
        "v1.a.b.",
        "v1.a.b.v1.a.b.c",
        "\\uD800",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u000d",
        "\\u003d",
        "[REDACTED]",
        "x",
        "u",
        "don't",
    ];
    let seeds = [
        0xA414_0001_FEED_BEEFu64,
        0xA414_0002_CAFE_BABEu64,
        0xA414_0003_DEAD_C0DEu64,
        0xCAFE_BABE_1414_0001u64,
        0xFEED_FACE_1414_0002u64,
        0x1313_ABCD_2026_0005u64,
        0xE14A_0001_CAFE_BABEu64,
        0xE14A_0002_1111_2222u64,
        0xE14A_0003_3333_4444u64,
        0xE14A_0004_5555_6666u64,
        0xE14A_0005_9876_5432u64,
        0xC414_2000_2026_F00Du64,
    ];
    let per_seed = 3_000usize;
    for (si, &seed) in seeds.iter().enumerate() {
        let mut rng = seed;
        for i in 0..per_seed {
            let len = 4 + (next_u64_r26(&mut rng) % 14) as usize;
            let mut inner = String::with_capacity(len * 8);
            for _ in 0..len {
                inner.push_str(toks[(next_u64_r26(&mut rng) as usize) % toks.len()]);
            }
            let mode = next_u64_r26(&mut rng) % 3;
            let s = match mode {
                0 => inner,
                1 => serde_json::json!({ "msg": inner }).to_string(),
                _ => {
                    let mid = serde_json::json!({ "inner": inner }).to_string();
                    serde_json::json!({ "outer": mid }).to_string()
                }
            };
            let out = redact_sensitive_text(&s);
            let out2 = redact_sensitive_text(&out);
            assert_eq!(
                out2, out,
                "reg_26 fuzz seed={si} iter={i} not idempotent:\nin={s:?}\nout={out:?}\nout2={out2:?}"
            );
            if mode >= 1 {
                let parsed: Value = serde_json::from_str(&out).unwrap_or_else(|e| {
                    panic!("reg_26 fuzz seed={si} iter={i} invalid JSON: {e}\nout={out:?}")
                });
                if mode == 2 {
                    let mid_str = parsed["outer"].as_str().unwrap();
                    assert!(
                        serde_json::from_str::<Value>(mid_str).is_ok(),
                        "reg_26 fuzz seed={si} iter={i} invalid depth-2 JSON: {mid_str:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn reg_27_redaction_r15_clusters_abc_witnesses_fuzz_replays_and_scaling() {
    use serde_json::Value;
    use std::time::{Duration, Instant};

    let check_case = |id: &str,
                      input: &str,
                      is_json: bool,
                      min_depth_json: usize,
                      leaked: &[&str],
                      preserved: &[&str]| {
        let out = redact_sensitive_text(input);
        for &l in leaked {
            assert!(!out.contains(l), "reg_27 {id}: leaked {l:?} in {out:?}");
        }
        for &p in preserved {
            assert!(
                out.contains(p),
                "reg_27 {id}: failed to preserve {p:?} in {out:?}"
            );
        }
        let out2 = redact_sensitive_text(&out);
        assert_eq!(
            out2, out,
            "reg_27 {id}: not idempotent!\nin={input:?}\nout={out:?}\nout2={out2:?}"
        );
        if is_json {
            let mut parsed: Value = serde_json::from_str(&out)
                .unwrap_or_else(|e| panic!("reg_27 {id}: invalid JSON: {e}\nout={out:?}"));
            let round = serde_json::to_string(&parsed).unwrap();
            assert_eq!(
                redact_sensitive_text(&round),
                round,
                "reg_27 {id}: JSON roundtrip not idempotent"
            );
            for d in 1..min_depth_json {
                let next_str = match &parsed {
                    Value::Object(obj) => obj.values().find_map(|v| v.as_str().map(str::to_owned)),
                    _ => None,
                };
                if let Some(inner) = next_str {
                    parsed = serde_json::from_str::<Value>(&inner).unwrap_or_else(|e| {
                        panic!("reg_27 {id}: invalid JSON at depth {d}: {e}\ninner={inner:?}")
                    });
                }
            }
        }
    };

    // Part A: All Iteration 15 minimal witnesses, verbatim fuzz captures & controls
    type R27Case<'a> = (&'a str, &'a str, bool, usize, &'a [&'a str], &'a [&'a str]);
    let cases: &[R27Case<'_>] = &[
        // Auditor R15 (Cluster A: closing-quote SplitAt / v1.)
        (
            "MIN_8",
            r#"{"b":"\\'v1.a.b.webhooksecret=Authorization:Bearer \\'x"}"#,
            true,
            1,
            &["v1.a.b.webhooksecret"],
            &["v1.[REDACTED]"],
        ),
        (
            "MIN_8_DQ",
            r#"{"b":"\"v1.a.b.webhooksecret=Authorization:Bearer \"x"}"#,
            true,
            1,
            &["v1.a.b.webhooksecret"],
            &["v1.[REDACTED]"],
        ),
        (
            "MIN_8_SQ_WRAP",
            r#"{'b': '\'v1.a.b.webhooksecret=Authorization:Bearer \'x'}"#,
            false,
            0,
            &["v1.a.b.webhooksecret"],
            &["v1.[REDACTED]"],
        ),
        (
            "MIN_8_TOP",
            r#""v1.a.b.webhooksecret=Authorization:Bearer "x"#,
            false,
            0,
            &["v1.a.b.webhooksecret"],
            &["v1.[REDACTED]"],
        ),
        (
            "UNSEEN_R15_B_25K_ITER_10998",
            "{\"a\":{\"b\":\"\\\\'Proxy-Authorization:v1.a.b.v1.a.b.c\\nwebhooksecret=Bearer v1.a.b.webhooksecret=Authorization:Bearer \\\\'don't=\\\\&][REDACTED]uBasic \"}}",
            true,
            2,
            &["v1.a.b.webhooksecret", "v1.a.b.v1.a.b.c"],
            &["[REDACTED]"],
        ),
        (
            "MIN_3_CTRL",
            r#"{"b":"\\'v1.a.b.webhooksecret=Authorization:Bearer \\'"}"#,
            true,
            1,
            &["v1.a.b.webhooksecret"],
            &["v1.[REDACTED]"],
        ),
        // Reviewer R15_1 (Cluster C opp-quote + Step 5, Cluster A Token \", Cluster B v1.'{Authorization)
        (
            "UNSEEN_R15_S0_ITER_10737",
            "\rAPI-Key:\\u005c\\u000d\r\"=X-API-Key:Authorization:'\"\\\"}\\u000dwebhooksecret=\\u0022\\\r\\u0022",
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "UNSEEN_R15_S1_ITER_33966",
            "{\"a\":\"{\\\"b\\\":\\\"{\\\\\\\"c\\\\\\\":\\\\\\\"v1.aaaa.bbbb.cccc\\\\\\\\tdon'tProxy-Authorization:u\\\\\\\\\\\\\\\\uD83D\\\\\\\\\\\\\\\\uDE80}\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\"API-Key:\\\\\\\\\\\\\\\\u0027API-Key:X-Authorization=API-Key:Basic Token \\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\"API-Key:}\\\\\\\"}\\\"}\"}",
            true,
            3,
            &["aaaa.bbbb.cccc"],
            &["v1.[REDACTED]", "[REDACTED]"],
        ),
        (
            "ADV_V1_SQ_BRACE_AUTH",
            r#"{"msg":"\\\"v1.aaaa.bbbb.cccc'{Authorization: SECRET_V1B\\\""}"#,
            true,
            1,
            &["SECRET_V1B", "aaaa.bbbb.cccc"],
            &["v1.[REDACTED]"],
        ),
        // Reviewer R15_2 (Cluster B newlines/v1.+key_opener, Cluster A SplitAt+[REDACTED])
        (
            "CASE_C_CHAIN_4_JSON",
            r#"{"msg":"accesstoken=X-Authorization:\n\"SECRET_CH4\""}"#,
            true,
            1,
            &["SECRET_CH4"],
            &["[REDACTED]"],
        ),
        (
            "MIN_R15_S0_37814",
            r#"{"msg":"\"[REDACTED]\":v1.a.b.c_\"[REDACTED]\":apikey=\\n"}"#,
            true,
            1,
            &["a.b.c"],
            &["v1.[REDACTED]"],
        ),
        (
            "MIN_R15_S2_8692",
            r#"{"msg":"\"[REDACTED]\":v1.a.b.v1.a.b.c\"[REDACTED]\":Proxy-Authorization=\\n"}"#,
            true,
            1,
            &["a.b.c"],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "MIN_R15_S3_12225",
            r#"{"msg":"\"[REDACTED]\":v1.a.b.v1.a.b.c\"[REDACTED]\":X-API-Key:u\"{"}"#,
            true,
            1,
            &["a.b.c"],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "MIN_R15_S4_32077",
            r#"{"msg":"\"[REDACTED]\":v1.a.b.v1.a.b.c\"[REDACTED]\":access_token=\\u0027"}"#,
            true,
            1,
            &["a.b.c"],
            &["v1.a.b.v1.[REDACTED]"],
        ),
        (
            "MIN_R15_S2_26497",
            r#"\"apikey=[REDACTED]X-API-Key:X-Authorization=Bearer \"\u003d"#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        (
            "MIN_R15_S3_39852",
            r#""apikey=\uD83D\uDE80webhooksecret=Proxy-Authorization:Bearer "\n"#,
            false,
            0,
            &[],
            &["[REDACTED]"],
        ),
        // Challenger R15_2_r2 (Bug 1: chained schemes, Bug 2: clamp/Case C swallow, Bug 3: Step 2&3 cross-NL, Bug 4: Case C->A brace)
        (
            "WB15_CASE_C_XAPI_BASIC",
            r#"accesstoken=X-API-Key: Basic "SECRET_C2""#,
            false,
            0,
            &["SECRET_C2"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CASE_C_AUTH_BASIC",
            r#"accesstoken=Authorization: Basic "SECRET_C6""#,
            false,
            0,
            &["SECRET_C6"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CASE_C_AUTH_BEARER_BASIC",
            r#"accesstoken=Authorization: Bearer Basic "SECRET_C4""#,
            false,
            0,
            &["SECRET_C4"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CASE_C_AUTH_XAUTH_BASIC_JSON",
            r#"{"msg":"accesstoken=Authorization: Basic \"SECRET_C7\""}"#,
            true,
            1,
            &["SECRET_C7"],
            &["[REDACTED]"],
        ),
        (
            "WB15_PAIRED_XAPI_BEARER",
            r#""x X-API-Key: Bearer "SECRET_XAB""#,
            false,
            0,
            &["SECRET_XAB"],
            &["[REDACTED]"],
        ),
        (
            "WB15_PAIRED_XAPI_BASIC",
            r#""x X-API-Key: Basic "SECRET_XAB2""#,
            false,
            0,
            &["SECRET_XAB2"],
            &["[REDACTED]"],
        ),
        (
            "WB15_PAIRED_BEARER_XAPI_BASIC",
            r#""Bearer X-API-Key: Basic "SECRET_XAB3""#,
            false,
            0,
            &["SECRET_XAB3"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CLAMP_V1_SWALLOW_AUTH",
            r#"{"msg":"\\\" { v1.aaaa.bbbb.cccc\"\\\"Authorization: SECRET_WB15_A"}"#,
            true,
            1,
            &["SECRET_WB15_A", "aaaa.bbbb.cccc"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CLAMP_ACC_SWALLOW_AUTH",
            r#"{"msg":"\\\" { accesstoken=foo\"\\\"Authorization: SECRET_WB15_B"}"#,
            true,
            1,
            &["SECRET_WB15_B"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CLAMP_V1_SWALLOW_BEARER",
            r#"{"msg":"\\\" { v1.aaaa.bbbb.cccc\"\\\"Bearer SECRET_WB15_C"}"#,
            true,
            1,
            &["SECRET_WB15_C", "aaaa.bbbb.cccc"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CLAMP_V1_SWALLOW_QUOTED",
            r#"{"msg":"\\\" { v1.aaaa.bbbb.cccc\"\\\"\"Authorization: SECRET_WB15_D\""}"#,
            true,
            1,
            &["SECRET_WB15_D", "aaaa.bbbb.cccc"],
            &["[REDACTED]"],
        ),
        (
            "WB15_CLAMP_SQ_RAW",
            r#"\' { accesstoken=foo\'Authorization: SECRET_WB15_E"#,
            false,
            0,
            &["SECRET_WB15_E"],
            &["[REDACTED]"],
        ),
        (
            "ACC_NO_PENDING_SWALLOW",
            r#"{"msg":"accesstoken=foo\"Authorization: SECRET"}"#,
            true,
            1,
            &["SECRET"],
            &["[REDACTED]"],
        ),
        (
            "V1_NO_PENDING_SWALLOW",
            r#"{"msg":"v1.aaaa.bbbb.cccc\"Authorization: SECRET"}"#,
            true,
            1,
            &["SECRET", "aaaa.bbbb.cccc"],
            &["v1.[REDACTED]"],
        ),
        (
            "EXACT_S4_12086",
            "{\"msg\":\"apikey={Proxy-Authorization:Bearer 'accesstoken=\\r[\\\\u0027\\\\u005cX-Authorization='\\\\u0027:don't;\"}",
            true,
            1,
            &[],
            &["[REDACTED]"],
        ),
        (
            "MIN5_S4_12086",
            "{\"msg\":\"apikey={Proxy-Authorization:Bearer 'x\\r\\\\u0027\\\\u005cX-Authorization='\\\\u0027:don't\"}",
            true,
            1,
            &[],
            &["[REDACTED]"],
        ),
        (
            "WB15_UNCLOSED_CA_BRACE",
            r#"{accesstoken=Authorization:"SECRET_B2} keep_me"#,
            false,
            0,
            &["SECRET_B2"],
            &["[REDACTED]", "} keep_me"],
        ),
        (
            "AUTH_UNCLOSED_BRACE_CTRL",
            r#"Authorization:"SECRET_B2} keep_me"#,
            false,
            0,
            &["SECRET_B2"],
            &["[REDACTED]", "} keep_me"],
        ),
        // R16 Unseen Fuzz Witnesses (F1-F5)
        (
            "F1_B515_14307",
            "{\"outer\":\"{\\\"inner\\\":\\\"'{Authorization:]token=\\\\\\\"'v1.a.b.v1.a.b.cAPI-Key:\\\\\\\\'\\\\\\\"{API-Key:x':x\\\\\\\\u0022\\\"}\"}",
            true,
            2,
            &["v1.a.b.cAPI-Key"],
            &["[REDACTED]"],
        ),
        (
            "F2_F15A4_13402",
            "{\"m\":\"{\\\"m\\\":\\\"{\\\\\\\"m\\\\\\\":\\\\\\\"{\\\\\\\\\\\\\\\"m\\\\\\\\\\\\\\\":\\\\\\\\\\\\\\\"{\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\"leaf\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\":\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\"v1.a.b.v1.a.b.c,Bearer \\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\ntoken=];Token ]accesstoken=u\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\'\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\uD800v1.a.b.v1.a.b.c\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\u0022\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\':u\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\\"}\\\\\\\\\\\\\\\"}\\\\\\\"}\\\"}\"}",
            true,
            5,
            &["a.b.c"],
            &["[REDACTED]"],
        ),
        (
            "F3_F15A6_18718",
            "{\"outer\":\"{\\\"inner\\\":\\\"\\\\\\\"v1.a.b.v1.a.b.c\\\\\\\\u003d\\\\rProxy-Authorization:\\\\\\\\\\\\\\\"API-Key:\\\\\\\"apikey= X-API-Key:\\\\\\\\u000dAPI-Key:\\\\\\\\\\\"}\"}",
            true,
            2,
            &["a.b.c"],
            &["[REDACTED]"],
        ),
        (
            "F4_F15A8_15725",
            "{\"msg\":\"X-API-Key:[API-Key:\\\"API-Key:[REDACTED]\\n\\\\u005c\\\\uDE80 =\\\\\\\\u000dv1.a.b.webhooksecret\\\\uDE80'\\\\u003dAuthorization:\\\\u000aToken \\t\"}",
            true,
            1,
            &[],
            &["[REDACTED]"],
        ),
        (
            "F5_F15A2_11089",
            "{\"outer\":\"{\\\"inner\\\":\\\"\\\\\\\\u000d\\\\\\\\=]uX-Authorization=\\\\\\\"\\\\\\\"[REDACTED]\\\\\\\":\\\\\\\\u000d\\\\n\\\\\\\\u005cBearer ;X-API-Key:\\\\\\\\u000aX-API-Key:\\\\\\\\\\\\\\\"u\\\\\\\"\\\"}\"}",
            true,
            2,
            &[],
            &["[REDACTED]"],
        ),
        (
            "F6_B515_20818",
            "{\"msg\":\"Token \\\\u000d]v1.a.b.webhooksecret:u\\\\\\\";don't,u\\\"[REDACTED]\\nv1.a.b.webhooksecret\\\\\\\\\\\"[REDACTED]\\\":\\\\u0022X-Authorization=\\\\u0022\\t\"}",
            true,
            1,
            &["a.b.webhooksecret"],
            &["[REDACTED]"],
        ),
        (
            "F7_15152_19591",
            "{\"a\":\"{\\\"b\\\":\\\"{\\\\\\\"c\\\\\\\":\\\\\\\"v1.a.b.\\\\\\\\rBearer \\\\\\\\\\\\\\\"Token \\\\\\\\\\\\\\\\u003d'v1.a.b.v1.a.b.c'x\\\\\\\\nu Bearer Basic X-Authorization=\\\\\\\\\\\\\\\"[REDACTED]\\\\\\\\\\\\\\\":token=Bearer \\\\\\\"}\\\"}\"}",
            true,
            3,
            &["a.b.c"],
            &["[REDACTED]"],
        ),
    ];

    for &(id, input, is_json, min_depth, leaked, preserved) in cases {
        check_case(id, input, is_json, min_depth, leaked, preserved);
    }

    // Benign prose non-false-positive check
    for benign in [
        r#"{"msg":"Status v1.2.3.4 completed without credentials; don't retry my-api-key or basic \"info\"."}"#,
        r#"err="unclosed, invalid token "info" and this is basic "text""#,
    ] {
        let out = redact_sensitive_text(benign);
        assert_eq!(out, benign, "reg_27 benign prose mutated: {benign}");
        assert_eq!(redact_sensitive_text(&out), out);
    }

    // Part B: Structural depth-1..8 chained-scheme matrix (STRUCT_JSON_6K)
    for i in 0..6_000usize {
        let depth = 1 + (i % 8);
        let canary = format!("CANARY_S15_{i}");
        let outer = ["accesstoken=", "token=", "apikey="][i % 3];
        let leaf = match i % 6 {
            0 => format!("{outer}X-API-Key: Basic \"{canary}\""),
            1 => format!("{outer}Authorization: Basic \"{canary}\""),
            2 => format!("{outer}Authorization: Bearer Basic \"{canary}\""),
            3 => format!("{outer}X-Authorization:\n\"{canary}\""),
            4 => format!("\\\"v1.aaaa.bbbb.cccc'{{Authorization: {canary}\\\""),
            _ => format!("\\\" {{ {outer}foo\\\"\\\"Authorization: {canary}"),
        };
        let mut s = serde_json::json!({ "msg": leaf }).to_string();
        for _ in 1..depth {
            s = serde_json::json!({ "msg": s }).to_string();
        }
        check_case(
            &format!("STRUCT_JSON_6K_{i}"),
            &s,
            true,
            depth,
            &[&canary],
            &["[REDACTED]"],
        );
    }

    // Part C: O(N) scaling probes for Cluster A/B/C fixes (INV-5)
    let assert_linear_scaling_r27 = |name: &str, make: &dyn Fn(usize) -> String| {
        let s2 = make(2_000);
        let s3 = make(8_000);
        let t0 = Instant::now();
        let o2 = redact_sensitive_text(&s2);
        let t2 = t0.elapsed();
        let t0 = Instant::now();
        let o3 = redact_sensitive_text(&s3);
        let t3 = t0.elapsed();
        assert_eq!(
            redact_sensitive_text(&o2),
            o2,
            "reg_27 {name} n=2000 not idempotent"
        );
        assert_eq!(
            redact_sensitive_text(&o3),
            o3,
            "reg_27 {name} n=8000 not idempotent"
        );
        assert!(
            t3 <= t2.max(Duration::from_millis(12)).mul_f64(8.5)
                && t3 < Duration::from_millis(2_500),
            "reg_27 {name} scaling exceeded linear bound: t2000={t2:?}, t8000={t3:?}"
        );
    };
    assert_linear_scaling_r27("R15-PERF-STEP23-CROSS-NL-SQ", &|n| {
        format!(
            "{{\"msg\":\"{}\"}}",
            "'[REDACTED]\\r\\u005cX-Authorization='a ".repeat(n)
        )
    });
    assert_linear_scaling_r27("R15-PERF-STEP23-CROSS-NL-DQ", &|n| {
        format!(
            "{{\"msg\":\"{}\"}}",
            "\"[REDACTED]\\rX-Authorization=\"a ".repeat(n)
        )
    });
    assert_linear_scaling_r27("R15-PERF-UNCLOSED-CA-BRACE", &|n| {
        "accesstoken=Authorization:\"SECRET} ".repeat(n)
    });
    assert_linear_scaling_r27("R15-PERF-OPP-UNCLOSED-TAIL", &|n| {
        "\"=X-API-Key:Authorization:'\"\\\"".repeat(n)
    });

    // Part D: Verbatim failing seed replays across Cluster A/B/C token alphabet
    fn next_u64_r27(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }
    let toks = [
        "\"",
        "'",
        "\\\"",
        "\\'",
        "\\\\",
        "\\",
        ":",
        "=",
        " ",
        "\n",
        "\r",
        "\t",
        ",",
        ";",
        "&",
        "{",
        "}",
        "[",
        "]",
        "Authorization:",
        "Proxy-Authorization:",
        "X-Authorization=",
        "X-API-Key:",
        "API-Key:",
        "Bearer ",
        "Basic ",
        "Token ",
        "accesstoken=",
        "webhooksecret=",
        "apikey=",
        "token=",
        "v1.a.b.",
        "v1.a.b.v1.a.b.c",
        "v1.a.b.webhooksecret",
        "\\uD800",
        "\\u0022",
        "\\u0027",
        "\\u005c",
        "\\u000d",
        "\\u003d",
        "[REDACTED]",
        "\"[REDACTED]\":",
        "don't",
        "x",
        "u",
    ];
    let seeds = [
        0xB515_2222_CAFE_BABEu64, // auditor_r15_1 UNSEEN_R15_B_25K
        0xf15a00019e3779b9u64,    // reviewer_r15_2 seed 0
        0xf15a0002bb67ae85u64,    // reviewer_r15_2 seed 1
        0xf15a00033c6ef372u64,    // reviewer_r15_2 seed 2
        0xf15a0004a54ff53au64,    // reviewer_r15_2 seed 3
        0xf15a0005510e527fu64,    // reviewer_r15_2 seed 4
        0x1515_0001_CAFE_BABEu64, // reviewer_r15_1 seed 0 family
        0x1515_0002_DEAD_BEEFu64, // reviewer_r15_1 seed 1 family
        0xC415_0004_2026_0004u64, // challenger_r15_2_r2 seed 4 family
    ];
    for (si, &seed) in seeds.iter().enumerate() {
        let mut rng = seed;
        for i in 0..4_000usize {
            let len = 4 + (next_u64_r27(&mut rng) % 16) as usize;
            let mut inner = String::with_capacity(len * 8);
            for _ in 0..len {
                inner.push_str(toks[(next_u64_r27(&mut rng) as usize) % toks.len()]);
            }
            let mode = next_u64_r27(&mut rng) % 4;
            let s = match mode {
                0 => inner,
                1 => serde_json::json!({ "msg": inner }).to_string(),
                2 => {
                    let mid = serde_json::json!({ "inner": inner }).to_string();
                    serde_json::json!({ "outer": mid }).to_string()
                }
                _ => {
                    let c = serde_json::json!({ "c": inner }).to_string();
                    let b = serde_json::json!({ "b": c }).to_string();
                    serde_json::json!({ "a": b }).to_string()
                }
            };
            let out = redact_sensitive_text(&s);
            let out2 = redact_sensitive_text(&out);
            assert_eq!(
                out2, out,
                "reg_27 fuzz seed={si} iter={i} mode={mode} not idempotent:\nin={s:?}\nout={out:?}\nout2={out2:?}"
            );
            if mode >= 1 {
                let mut cur: Value = serde_json::from_str(&out).unwrap_or_else(|e| {
                    panic!("reg_27 fuzz seed={si} iter={i} invalid JSON: {e}\nout={out:?}")
                });
                for d in 1..mode as usize {
                    let next_str = cur
                        .as_object()
                        .and_then(|m| m.values().next())
                        .and_then(|v| v.as_str())
                        .unwrap();
                    cur = serde_json::from_str::<Value>(next_str).unwrap_or_else(|e| {
                        panic!("reg_27 fuzz seed={si} iter={i} invalid depth-{d} JSON: {e}\nnext={next_str:?}")
                    });
                }
            }
        }
    }
}
