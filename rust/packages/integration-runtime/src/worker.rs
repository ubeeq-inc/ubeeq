use crate::crypto::{redact_sensitive_text, sha256_hex};
use crate::memory_store::CrashPoint;
use crate::network::{AllowedHostPolicy, AuthorizedHttpBridge};
use crate::policy::{evaluate_execution_authority, evaluate_registration_policy};
use crate::ports::{
    ActorContext, ClockPort, HostAuthorityPort, HostMediaPort, HostPersistencePort, HostSecretPort,
    OutboundHttpPort, PersistenceWrite, SecretPayload, SecurityAlertKind, TelemetryPort,
    TransitionTelemetryEvent, WriteCondition,
};
use crate::records::{
    ActivityEventRecord, AttemptOutboxLease, ConnectionGrantRecord, IntegrationJobSummary,
    InventoryItemRecord, InventorySourceMapping, JobPayloadKind, MembershipProjection,
    MembershipStateRecord, ReceiptAndEventInbox, ReceiptRecord, ScopeKey, SourceMappingRecord,
    WebhookInboxRecord,
};
use crate::service::ProviderRegistry;
use crate::state_machine::{apply_reconcile_outcome, apply_step_outcome, transition_job_state};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use ubeeq_integration_contracts::{
    ActorId, AssetId, AuthorizedStepContext, CellId, DerivedGrantRevocationRequest, EventId,
    ExecutionReceiptDraft, ImportMode, IntegrationError, InventoryItemId, InventoryPageRequest,
    IsoTimestamp, JobDetail, JobId, JobState, NonEmptyString, NormalizedProviderEvent,
    ReceiptDetail, ReceiptDisposition, ReceiptId, ReconciliationHint, RegistrationMode,
    RemoteState, RequestId, StepCheckpoint, StepOutcome, StepOutcomeKind, TargetProviderSlug,
    VisibilityLevel, WebhookVerificationResult, WorkId,
};

pub const MAX_WEBHOOK_BYTES: usize = 1024 * 1024;

pub struct WorkerContext<'a> {
    pub registry: &'a ProviderRegistry,
    pub authority: &'a dyn HostAuthorityPort,
    pub secrets: &'a dyn HostSecretPort,
    pub persistence: &'a dyn HostPersistencePort,
    pub media: &'a dyn HostMediaPort,
    pub http: Arc<dyn OutboundHttpPort>,
    pub clock: &'a dyn ClockPort,
    pub telemetry: &'a dyn TelemetryPort,
    pub allow_http_local_test: bool,
    pub crash_probe: Option<&'a dyn Fn(CrashPoint) -> Result<(), IntegrationError>>,
}

pub(crate) fn parse_rfc3339(iso: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(iso, &Rfc3339).ok()
}

/// Instant comparison `lhs <= rhs` (fails closed as `true` for expiry checks if unparseable).
pub(crate) fn iso_le_expiry(lhs: &str, rhs: &str) -> bool {
    match (parse_rfc3339(lhs), parse_rfc3339(rhs)) {
        (Some(a), Some(b)) => a <= b,
        _ => true,
    }
}

/// Instant comparison `lhs <= rhs` for due/outbox scheduling (requires valid parse).
pub(crate) fn iso_le_due(lhs: &str, rhs: &str) -> bool {
    match (parse_rfc3339(lhs), parse_rfc3339(rhs)) {
        (Some(a), Some(b)) => a <= b,
        _ => false,
    }
}

/// Instant comparison `lhs > rhs` (returns `false` if unparseable so jobs/leases do not stick).
pub(crate) fn iso_gt(lhs: &str, rhs: &str) -> bool {
    match (parse_rfc3339(lhs), parse_rfc3339(rhs)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

pub fn add_seconds_to_iso(base_iso: &str, seconds: i64) -> IsoTimestamp {
    let dt = OffsetDateTime::parse(base_iso, &Rfc3339).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let clamped = match dt.checked_add(time::Duration::seconds(seconds)) {
        Some(next) if next.year() > 9999 => {
            OffsetDateTime::parse("9999-12-31T23:59:59Z", &Rfc3339).expect("const")
        }
        Some(next) if next.year() < 0 => {
            OffsetDateTime::parse("0000-01-01T00:00:00Z", &Rfc3339).expect("const")
        }
        Some(next) => next,
        None if seconds >= 0 => {
            OffsetDateTime::parse("9999-12-31T23:59:59Z", &Rfc3339).expect("const")
        }
        None => OffsetDateTime::parse("0000-01-01T00:00:00Z", &Rfc3339).expect("const"),
    };
    let formatted = clamped
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
    IsoTimestamp::try_new(formatted).expect("valid iso")
}

pub fn job_detail_from_record(job: &AttemptOutboxLease) -> JobDetail {
    JobDetail {
        job_id: job.job_id.clone(),
        provider: job.provider,
        operation: job.operation.clone(),
        state: job.state,
        remote_state: job.remote_state,
        last_outcome: job.last_outcome,
        revision: job.revision,
        receipt_id: job.receipt_id.clone(),
        safe_error: job.safe_error.clone(),
        next_action: job.next_action.clone(),
        updated_at: job.updated_at.clone(),
    }
}

/// Recovers unpublished `OutboxEntry` records older than `grace_seconds` and emits queue wakeups.
pub async fn dispatch_outbox_tick(
    wctx: &WorkerContext<'_>,
    scope: &ScopeKey,
    grace_seconds: u64,
    limit: u32,
) -> Result<usize, IntegrationError> {
    let now_iso = wctx.clock.now_iso();
    let cutoff = add_seconds_to_iso(
        now_iso.as_str(),
        -(i64::try_from(grace_seconds).unwrap_or(i64::MAX)),
    );
    let entries = wctx
        .persistence
        .list_unpublished_outbox(scope, cutoff.as_str(), limit)
        .await?;

    let mut dispatched = 0usize;
    for mut entry in entries {
        wctx.telemetry
            .notify_queue_wakeup(&entry.scope, &entry.job_id, entry.schema_version)
            .await?;
        let prev_rev = entry.revision;
        entry.published_at = Some(now_iso.clone());
        entry.dispatch_attempts += 1;
        entry.revision += 1;
        let write = PersistenceWrite::PutOutbox(entry, WriteCondition::ExactRevision(prev_rev));
        if wctx.persistence.commit(vec![write]).await.is_ok() {
            dispatched += 1;
        }
    }
    Ok(dispatched)
}

fn build_host_policy(
    descriptor: &ubeeq_integration_contracts::ProviderDescriptor,
    instance_url: Option<&str>,
    allow_http_local_test: bool,
) -> AllowedHostPolicy {
    let mut hosts = descriptor.allowed_hosts.clone();
    if descriptor.supports_custom_instance_url
        && let Some(raw) = instance_url
        && let Ok(parsed) = url::Url::parse(raw)
        && let Some(h) = parsed.host_str()
    {
        hosts.push(h.to_string());
    }
    AllowedHostPolicy {
        allowed_hosts: hosts,
        allow_http_local_test,
        allowed_test_ports: if allow_http_local_test {
            vec![8080, 8443, 3000, 9000]
        } else {
            Vec::new()
        },
    }
}

async fn resolve_auth_header(
    secrets: &dyn HostSecretPort,
    scope: &ScopeKey,
    conn: &ConnectionGrantRecord,
) -> Result<Option<String>, IntegrationError> {
    let Some(secret_ref) = &conn.secret_ref else {
        return Ok(None);
    };
    let raw = secrets.get_secret(scope, secret_ref).await?;
    let payload: SecretPayload = serde_json::from_slice(&raw).map_err(|e| {
        IntegrationError::service_unavailable(
            "SECRET_DECODE_FAILED",
            format!("Corrupt connection secret payload: {e}"),
            RequestId::try_new("req_secret_dec").expect("literal"),
        )
    })?;
    if let Some(tok) = payload.access_token {
        return Ok(Some(format!("Bearer {tok}")));
    }
    if let Some(api_key) = payload.api_key {
        return Ok(Some(format!("Bearer {api_key}")));
    }
    Ok(None)
}

fn build_actor_ctx(job: &AttemptOutboxLease, req_id: &RequestId) -> ActorContext {
    ActorContext {
        scope: job.scope.clone(),
        creator_id: job.creator_id.clone(),
        actor_id: job.actor_id.clone(),
        actor_roles: vec!["owner".to_string()],
        organization_id: None,
        is_operator: false,
        request_id: req_id.clone(),
    }
}

/// Claims a lease on `job_id`, enforces execution-time authority, persists
/// `provider_idempotency_key` BEFORE remote write, runs one step, and commits outcome atomically.
pub async fn claim_and_execute_job(
    wctx: &WorkerContext<'_>,
    scope: &ScopeKey,
    job_id: &JobId,
    worker_id: &str,
    lease_duration_seconds: u64,
) -> Result<JobDetail, IntegrationError> {
    let req_id = RequestId::try_new(format!("req_wk_{}", wctx.clock.new_uuid_v4())).expect("req");
    let now = wctx.clock.now_iso();
    let mut job = wctx
        .persistence
        .get_job(scope, job_id)
        .await?
        .ok_or_else(|| IntegrationError::not_found("NOT_FOUND", "Job not found", req_id.clone()))?;

    // If a previous worker died/expired after persisting a submission attempt, NEVER write again:
    // transition directly to Uncertain and run reconciliation.
    // If lease expired BEFORE any remote submission attempt, reclaim cleanly to RetryWait.
    if job.state == JobState::Running {
        let expired = job
            .lease_expires_at
            .as_ref()
            .is_none_or(|exp| iso_le_expiry(exp.as_str(), now.as_str()));
        if !expired {
            return Err(IntegrationError::conflict(
                "LEASE_HELD",
                "Job lease is currently held by an active worker",
                req_id,
                None,
            ));
        }
        let prev_rev = job.revision;
        if job.has_unreconciled_submission_attempt || job.receipt_id.is_some() {
            let target = if job.has_unreconciled_submission_attempt {
                JobState::Uncertain
            } else {
                JobState::Verifying
            };
            transition_job_state(&mut job, target, now.clone(), &req_id)?;
            job.lease_owner = None;
            job.lease_expires_at = None;
            job.revision += 1;
            let proj = IntegrationJobSummary {
                scope: job.scope.clone(),
                id: job.job_id.clone(),
                integration_account_id: job.connection_id.clone(),
                operation: job.operation.clone(),
                state: IntegrationJobSummary::projected_state(job.state).to_string(),
                revision: job.revision,
            };
            wctx.persistence
                .commit(vec![
                    PersistenceWrite::PutJobAndLease(
                        job.clone(),
                        WriteCondition::ExactRevision(prev_rev),
                    ),
                    PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
                ])
                .await?;
            return reconcile_uncertain_job(wctx, scope, job_id, worker_id).await;
        }
        // Expired before submission: reclaim lease back to RetryWait and continue claiming
        transition_job_state(&mut job, JobState::RetryWait, now.clone(), &req_id)?;
        job.lease_owner = None;
        job.lease_expires_at = None;
        job.next_due_at = now.clone();
        job.revision += 1;
        let proj = IntegrationJobSummary {
            scope: job.scope.clone(),
            id: job.job_id.clone(),
            integration_account_id: job.connection_id.clone(),
            operation: job.operation.clone(),
            state: IntegrationJobSummary::projected_state(job.state).to_string(),
            revision: job.revision,
        };
        wctx.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(
                    job.clone(),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
            ])
            .await?;
    }

    if job.state == JobState::CancelRequested {
        let expired = job
            .lease_expires_at
            .as_ref()
            .is_none_or(|exp| iso_le_expiry(exp.as_str(), now.as_str()));
        if !expired {
            return Err(IntegrationError::conflict(
                "LEASE_HELD",
                "Job lease is currently held by an active worker",
                req_id,
                None,
            ));
        }
        if job.has_unreconciled_submission_attempt || job.receipt_id.is_some() {
            return reconcile_uncertain_job(wctx, scope, job_id, worker_id).await;
        }
        let prev_rev = job.revision;
        let from_state = job.state;
        transition_job_state(&mut job, JobState::Cancelled, now.clone(), &req_id)?;
        job.lease_owner = None;
        job.lease_expires_at = None;
        job.safe_error = None;
        job.next_action = None;
        job.revision += 1;
        let proj = IntegrationJobSummary {
            scope: job.scope.clone(),
            id: job.job_id.clone(),
            integration_account_id: job.connection_id.clone(),
            operation: job.operation.clone(),
            state: IntegrationJobSummary::projected_state(job.state).to_string(),
            revision: job.revision,
        };
        wctx.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(
                    job.clone(),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
            ])
            .await?;
        wctx.telemetry.record_transition(TransitionTelemetryEvent {
            correlation_id: req_id.clone(),
            product_code: job.scope.product_code,
            cell_id: job.scope.cell_id.clone(),
            provider: job.provider,
            operation: job.operation.clone(),
            registration_mode: RegistrationMode::ManagedUbeeqApp,
            attempt: job.attempt,
            from_state,
            to_state: job.state,
            remote_state: job.remote_state,
            duration_ms: 0,
            outcome_kind: None,
            safe_reason_code: None,
        });
        return Ok(job_detail_from_record(&job));
    }

    if job.state == JobState::Uncertain {
        return Err(IntegrationError::conflict(
            "UNCERTAIN_REQUIRES_RECONCILE",
            "Uncertain job must be reconciled before any retry or execution",
            req_id,
            Some("reconcile".to_string()),
        ));
    }

    if job.state == JobState::Verifying {
        if iso_gt(job.next_due_at.as_str(), now.as_str()) {
            return Err(IntegrationError::conflict(
                "JOB_NOT_DUE",
                "Verifying job backoff window has not elapsed",
                req_id,
                None,
            ));
        }
        return reconcile_uncertain_job(wctx, scope, job_id, worker_id).await;
    }

    // Defense-in-depth: if any non-Running job carries an unreconciled submission attempt
    // or an already-committed receipt_id, NEVER invoke execute_step — route strictly to
    // Uncertain/Verifying + reconcile_uncertain_job.
    if job.has_unreconciled_submission_attempt || job.receipt_id.is_some() {
        let prev_rev = job.revision;
        let target = if job.has_unreconciled_submission_attempt {
            JobState::Uncertain
        } else {
            JobState::Verifying
        };
        transition_job_state(&mut job, target, now.clone(), &req_id)?;
        job.lease_owner = None;
        job.lease_expires_at = None;
        job.revision += 1;
        let proj = IntegrationJobSummary {
            scope: job.scope.clone(),
            id: job.job_id.clone(),
            integration_account_id: job.connection_id.clone(),
            operation: job.operation.clone(),
            state: IntegrationJobSummary::projected_state(job.state).to_string(),
            revision: job.revision,
        };
        wctx.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(
                    job.clone(),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
            ])
            .await?;
        return reconcile_uncertain_job(wctx, scope, job_id, worker_id).await;
    }

    if job.state == JobState::Scheduled {
        if iso_gt(job.next_due_at.as_str(), now.as_str()) {
            return Err(IntegrationError::conflict(
                "JOB_NOT_DUE",
                "Scheduled job is not yet due",
                req_id,
                None,
            ));
        }
        let prev_rev = job.revision;
        transition_job_state(&mut job, JobState::Queued, now.clone(), &req_id)?;
        job.revision += 1;
        wctx.persistence
            .commit(vec![PersistenceWrite::PutJobAndLease(
                job.clone(),
                WriteCondition::ExactRevision(prev_rev),
            )])
            .await?;
    }

    if !matches!(job.state, JobState::Queued | JobState::RetryWait) {
        return Err(IntegrationError::conflict(
            "INVALID_STATE_TRANSITION",
            format!(
                "Job in state '{}' cannot be claimed for execution",
                job.state.as_str()
            ),
            req_id,
            None,
        ));
    }

    if iso_gt(job.next_due_at.as_str(), now.as_str()) {
        return Err(IntegrationError::conflict(
            "JOB_NOT_DUE",
            "Job backoff/schedule window has not elapsed",
            req_id,
            None,
        ));
    }

    // Cooperative cancel before dispatch
    if job.cancel_requested {
        let prev_rev = job.revision;
        transition_job_state(&mut job, JobState::Cancelled, now.clone(), &req_id)?;
        job.revision += 1;
        wctx.persistence
            .commit(vec![PersistenceWrite::PutJobAndLease(
                job.clone(),
                WriteCondition::ExactRevision(prev_rev),
            )])
            .await?;
        return Ok(job_detail_from_record(&job));
    }

    // Step 1: Claim lease atomically
    let prev_rev = job.revision;
    let from_state = job.state;
    transition_job_state(&mut job, JobState::Running, now.clone(), &req_id)?;
    job.fence_token += 1;
    job.attempt += 1;
    job.lease_owner = Some(worker_id.to_string());
    job.lease_expires_at = Some(add_seconds_to_iso(
        now.as_str(),
        i64::try_from(lease_duration_seconds).unwrap_or(i64::MAX),
    ));
    job.revision += 1;

    let active_fence = job.fence_token;
    let lease_cond = WriteCondition::ActiveLease {
        fence_token: active_fence,
        lease_owner: worker_id.to_string(),
    };

    wctx.persistence
        .commit(vec![PersistenceWrite::PutJobAndLease(
            job.clone(),
            WriteCondition::ExactRevision(prev_rev),
        )])
        .await?;

    // Step 2: Re-verify connection, revocation generation & authority before any remote effect
    let conn = match wctx
        .persistence
        .get_connection(scope, &job.connection_id)
        .await
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            let err =
                IntegrationError::not_found("NOT_FOUND", "Connection not found", req_id.clone());
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
        Err(err) => {
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
    };

    let is_remote_revocation = matches!(job.payload_kind, JobPayloadKind::RemoteRevocation { .. });
    if !is_remote_revocation
        && (conn.disconnected_at.is_some()
            || conn.revocation_generation != job.connection_revocation_generation)
    {
        return finish_job_blocked(
            wctx,
            &mut job,
            lease_cond,
            "CONNECTION_DISCONNECTED",
            "Connection disconnected or fenced before step execution",
            Some("reconnect".to_string()),
            from_state,
            &req_id,
        )
        .await;
    }

    let Some(provider_adapter) = wctx.registry.get(job.provider) else {
        let err = IntegrationError::unprocessable_entity(
            "PROVIDER_NOT_REGISTERED",
            format!("Provider '{}' is not registered", job.provider),
            req_id.clone(),
        );
        return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
    };
    let descriptor = provider_adapter.descriptor();

    let actor_ctx = build_actor_ctx(&job, &req_id);
    let authority = match wctx
        .authority
        .check_actor_authority(&actor_ctx, job.provider)
        .await
    {
        Ok(a) => a,
        Err(err) => {
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
    };

    if !is_remote_revocation
        && (!authority.creator_active
            || !authority.actor_allowed_manage
            || !authority.active_holds.is_empty())
    {
        return finish_job_blocked(
            wctx,
            &mut job,
            lease_cond,
            "AUTHORITY_REVOKED",
            "Authority or hold check failed at worker execution",
            None,
            from_state,
            &req_id,
        )
        .await;
    }

    // Fail closed if capability manifest is unavailable for non-revocation jobs
    let cap_summary = if !is_remote_revocation {
        let Some(cap) = &authority.capability_summary else {
            let err = IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Provider capability manifest unavailable at worker execution",
                req_id.clone(),
            );
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        };
        Some(cap)
    } else {
        authority.capability_summary.as_ref()
    };

    // Pre-flight authority, Work, Approval, and Auth header resolution BEFORE Step 3 persistence
    let auth_header = match resolve_auth_header(wctx.secrets, scope, &conn).await {
        Ok(h) => h,
        Err(err) => {
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
    };

    if let JobPayloadKind::Operation {
        operation,
        approval_id,
        preview_digest,
        ..
    } = &job.payload_kind
    {
        let cap = cap_summary.expect("checked fail-closed above");
        if let Err(err) =
            evaluate_registration_policy(scope, &authority, cap, conn.registration_mode, &req_id)
        {
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
        let work_snap = if let Some((work_id, work_rev)) = operation.work_ref() {
            match wctx
                .authority
                .check_work_authority(
                    scope,
                    &job.creator_id,
                    work_id,
                    work_rev,
                    operation.assets(),
                )
                .await
            {
                Ok(w) => Some(w),
                Err(err) => {
                    return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                        .await;
                }
            }
        } else {
            None
        };

        let approval = if let Some(aid) = approval_id {
            match wctx.persistence.get_approval(scope, aid).await {
                Ok(a) => a,
                Err(err) => {
                    return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                        .await;
                }
            }
        } else {
            None
        };
        let required_scopes = descriptor
            .scope_requirements
            .get(operation.operation_name().as_str())
            .cloned()
            .unwrap_or_default();

        if let Err(err) = evaluate_execution_authority(
            scope,
            &authority,
            cap,
            &conn,
            None,
            operation,
            &required_scopes,
            work_snap.as_ref(),
            approval.as_ref(),
            Some(preview_digest.as_str()),
            false,
            &req_id,
        ) {
            return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id).await;
        }
    }

    // Step 3: Persist deterministic provider_idempotency_key BEFORE remote submission
    let idempotency_seed = format!(
        "{}|{}|{}|{}|{}",
        scope.product_code.as_str(),
        scope.tenant_id.as_str(),
        scope.cell_id.as_str(),
        job.job_id.as_str(),
        job.attempt
    );
    let provider_idem_key = sha256_hex(idempotency_seed.as_bytes());
    job.provider_idempotency_key = Some(provider_idem_key.clone());
    job.has_unreconciled_submission_attempt = true;
    job.revision += 1;
    wctx.persistence
        .commit(vec![PersistenceWrite::PutJobAndLease(
            job.clone(),
            lease_cond.clone(),
        )])
        .await?;

    if let Some(probe) = wctx.crash_probe {
        probe(CrashPoint::AfterPersistIdempotencyKeyBeforeRemoteWrite)?;
    }

    // Step 4: Execute payload with narrow AuthorizedHttpBridge
    let host_policy = build_host_policy(
        descriptor,
        conn.instance_url.as_deref(),
        wctx.allow_http_local_test,
    );
    let bridge = AuthorizedHttpBridge::new(Arc::clone(&wctx.http), host_policy, auth_header);
    let step_ctx = AuthorizedStepContext {
        product_code: scope.product_code,
        tenant_id: scope.tenant_id.clone(),
        creator_id: job.creator_id.clone(),
        cell_id: scope.cell_id.clone(),
        connection_id: job.connection_id.clone(),
        registration_mode: conn.registration_mode,
        instance_url: conn.instance_url.clone(),
        granted_scopes: conn.granted_scopes.clone(),
        actor_id: actor_ctx.actor_id.clone(),
        correlation_id: req_id.clone(),
        attempt: job.attempt,
        provider_idempotency_key: provider_idem_key.clone(),
        cancel_requested: job.cancel_requested,
        http: &bridge,
    };

    let outcome = match &job.payload_kind {
        JobPayloadKind::Operation { operation, .. } => {
            let Some(pub_adapter) = provider_adapter.publication() else {
                let err = IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "Provider does not implement PublicationAdapter",
                    req_id.clone(),
                );
                return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                    .await;
            };
            pub_adapter
                .execute_step(&step_ctx, operation, job.checkpoint.as_ref())
                .await
        }
        JobPayloadKind::InventorySnapshot {
            inventory_id,
            destination_id,
            max_items,
            cursor,
        } => {
            let Some(inv_adapter) = provider_adapter.inventory() else {
                let err = IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "Provider does not implement InventoryAdapter",
                    req_id.clone(),
                );
                return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                    .await;
            };
            let effective_cursor = job
                .checkpoint
                .as_ref()
                .and_then(|c| c.cursor.clone())
                .or_else(|| cursor.clone());
            let page_req = InventoryPageRequest {
                destination_id: destination_id.clone(),
                cursor: effective_cursor,
                max_items: *max_items,
            };
            match inv_adapter.snapshot_page(&step_ctx, &page_req).await {
                Ok(page) => {
                    if let Err(err) = commit_inventory_page(wctx, &job, inventory_id, &page).await {
                        return finish_job_failed(
                            wctx, &mut job, lease_cond, err, from_state, &req_id,
                        )
                        .await;
                    }
                    if let Some(next_c) = page.next_cursor {
                        StepOutcome::ContinueWithCheckpoint {
                            checkpoint: StepCheckpoint {
                                stage: NonEmptyString::try_new("inventory_page").expect("literal"),
                                cursor: Some(next_c),
                                uploaded_offset: None,
                                total_bytes: None,
                                ticket_ref: None,
                                last_confirmed_item: None,
                                state: BTreeMap::new(),
                            },
                            next_due_after_seconds: Some(0),
                        }
                    } else {
                        StepOutcome::CompletedWithReceipt {
                            receipt: ExecutionReceiptDraft {
                                remote_id: inventory_id.as_str().to_string(),
                                remote_version: None,
                                observed_remote_state: RemoteState::Private,
                                observed_visibility: VisibilityLevel::Private,
                                verified_at: wctx.clock.now_iso(),
                                disposition: ReceiptDisposition::Succeeded,
                                provenance: BTreeMap::new(),
                            },
                        }
                    }
                }
                Err(err) => StepOutcome::TerminalFailure {
                    error: err,
                    observed_remote_state: None,
                },
            }
        }
        JobPayloadKind::SelectiveImport {
            inventory_id,
            items,
            import_mode,
        } => {
            let Some(inv_adapter) = provider_adapter.inventory() else {
                let err = IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "Provider does not implement InventoryAdapter",
                    req_id.clone(),
                );
                return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                    .await;
            };
            execute_selective_import(
                wctx,
                &job,
                descriptor,
                inv_adapter,
                &step_ctx,
                inventory_id,
                items,
                *import_mode,
                &req_id,
            )
            .await
        }
        JobPayloadKind::RemoteRevocation { .. } => {
            let Some(conn_adapter) = provider_adapter.connection() else {
                let err = IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "Provider does not implement ConnectionAdapter",
                    req_id.clone(),
                );
                return finish_job_failed(wctx, &mut job, lease_cond, err, from_state, &req_id)
                    .await;
            };
            match conn_adapter.revoke_grant(&step_ctx).await {
                Ok(_rev) => StepOutcome::CompletedWithReceipt {
                    receipt: ExecutionReceiptDraft {
                        remote_id: job.connection_id.as_str().to_string(),
                        remote_version: None,
                        observed_remote_state: RemoteState::Withdrawn,
                        observed_visibility: VisibilityLevel::Private,
                        verified_at: wctx.clock.now_iso(),
                        disposition: ReceiptDisposition::Succeeded,
                        provenance: BTreeMap::new(),
                    },
                },
                Err(err) => StepOutcome::TerminalFailure {
                    error: err,
                    observed_remote_state: None,
                },
            }
        }
    };

    if let Some(probe) = wctx.crash_probe {
        probe(CrashPoint::AfterRemoteWriteBeforeReceiptCommit)?;
    }

    // Re-read job to detect cooperative cancel requested while step was in-flight
    if let Ok(Some(latest_job)) = wctx.persistence.get_job(scope, job_id).await {
        job.cancel_requested = latest_job.cancel_requested;
        if latest_job.state == JobState::CancelRequested {
            job.state = JobState::CancelRequested;
        }
    }

    commit_step_outcome(
        wctx, &mut job, &conn, lease_cond, outcome, from_state, &req_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_selective_import(
    wctx: &WorkerContext<'_>,
    job: &AttemptOutboxLease,
    descriptor: &ubeeq_integration_contracts::ProviderDescriptor,
    inv_adapter: &dyn ubeeq_integration_contracts::InventoryAdapter,
    step_ctx: &AuthorizedStepContext<'_>,
    inventory_id: &ubeeq_integration_contracts::InventoryId,
    items: &[ubeeq_integration_contracts::ImportItemSelection],
    import_mode: ImportMode,
    req_id: &RequestId,
) -> StepOutcome {
    let mut inv_items_map: BTreeMap<String, InventoryItemRecord> = BTreeMap::new();
    let mut cursor_owned: Option<String> = None;
    loop {
        match wctx
            .persistence
            .list_inventory_items(&job.scope, inventory_id, cursor_owned.as_deref(), 200)
            .await
        {
            Ok(page) => {
                for rec in page.items {
                    inv_items_map.insert(rec.id.as_str().to_string(), rec);
                }
                if page.next_cursor.is_none() {
                    break;
                }
                cursor_owned = page.next_cursor;
            }
            Err(err) => {
                return StepOutcome::TerminalFailure {
                    error: err,
                    observed_remote_state: None,
                };
            }
        }
    }

    let start_idx = job
        .checkpoint
        .as_ref()
        .and_then(|cp| {
            cp.state
                .get("nextIndex")
                .and_then(|v| v.as_u64())
                .map(|i| i as usize)
                .or_else(|| {
                    cp.last_confirmed_item.as_deref().and_then(|last| {
                        items
                            .iter()
                            .position(|it| it.item_id.as_str() == last)
                            .map(|p| p + 1)
                    })
                })
        })
        .unwrap_or(0)
        .min(items.len());

    let max_bytes = descriptor.limits.max_file_bytes.max(1);
    let mut imported_count = start_idx;
    let mut last_confirmed_id: Option<String> = job
        .checkpoint
        .as_ref()
        .and_then(|cp| cp.last_confirmed_item.clone());
    let mut imported_remote_ids: Vec<String> = Vec::new();

    for (rel_idx, item) in items[start_idx..].iter().enumerate() {
        let idx = start_idx + rel_idx;
        let inv_item = inv_items_map.get(item.item_id.as_str());
        let expected_mime = inv_item
            .and_then(|it| it.metadata.get("mimeType"))
            .and_then(|v| v.as_str())
            .unwrap_or("application/octet-stream");

        let mut sink = match wctx
            .media
            .open_quarantine_sink(&job.scope, &job.creator_id, expected_mime, max_bytes, 3600)
            .await
        {
            Ok(s) => s,
            Err(err) => {
                return StepOutcome::TerminalFailure {
                    error: err,
                    observed_remote_state: None,
                };
            }
        };

        let outcome = inv_adapter
            .import_item(step_ctx, item, import_mode, sink.as_mut())
            .await;

        match outcome {
            StepOutcome::CompletedWithReceipt { receipt } => {
                let mut qref_opt = receipt
                    .provenance
                    .get("quarantineRef")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let scan_str = receipt
                    .provenance
                    .get("scanStatus")
                    .and_then(|v| v.as_str());
                let actual_sha = receipt.provenance.get("sha256").and_then(|v| v.as_str());
                let expected_sha = inv_item
                    .and_then(|it| it.metadata.get("sha256"))
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        receipt
                            .provenance
                            .get("expectedSha256")
                            .and_then(|v| v.as_str())
                    });
                let size_bytes = receipt.provenance.get("sizeBytes").and_then(|v| v.as_u64());
                let mime_type = receipt
                    .provenance
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .unwrap_or(expected_mime);

                if import_mode == ImportMode::ApprovedSourceCopy {
                    if qref_opt.is_none() {
                        match sink.finalize_quarantine(mime_type).await {
                            Ok(q) => qref_opt = Some(q),
                            Err(err) => {
                                let _ = sink.abort_quarantine().await;
                                return StepOutcome::TerminalFailure {
                                    error: err,
                                    observed_remote_state: None,
                                };
                            }
                        }
                    }

                    let mut media_err: Option<IntegrationError> = None;
                    if matches!(
                        scan_str,
                        Some("infected") | Some("failed") | Some("pending")
                    ) {
                        media_err = Some(IntegrationError::unprocessable_entity(
                            "MEDIA_POLICY_VIOLATION",
                            format!("Quarantined import media failed scan ({scan_str:?})"),
                            req_id.clone(),
                        ));
                    } else if let (Some(exp), Some(act)) = (expected_sha, actual_sha)
                        && exp != act
                    {
                        media_err = Some(IntegrationError::unprocessable_entity(
                            "MEDIA_DIGEST_MISMATCH",
                            "Quarantined import media digest mismatch",
                            req_id.clone(),
                        ));
                    } else if size_bytes.is_some_and(|sz| sz > descriptor.limits.max_file_bytes) {
                        media_err = Some(IntegrationError::bad_request(
                            "PAYLOAD_TOO_LARGE",
                            "Imported media exceeded provider max_file_bytes limit",
                            req_id.clone(),
                        ));
                    } else if !descriptor.accepted_media.is_empty()
                        && mime_type != "application/octet-stream"
                        && !descriptor.accepted_media.iter().any(|m| m == mime_type)
                    {
                        media_err = Some(IntegrationError::unprocessable_entity(
                            "MEDIA_POLICY_VIOLATION",
                            format!("Imported media MIME '{mime_type}' is not accepted"),
                            req_id.clone(),
                        ));
                    }

                    if let Some(err) = media_err {
                        if let Some(qref) = &qref_opt {
                            let _ = wctx.media.cleanup_quarantine(&job.scope, qref).await;
                        }
                        let _ = sink.abort_quarantine().await;
                        return StepOutcome::TerminalFailure {
                            error: err,
                            observed_remote_state: None,
                        };
                    }
                } else if qref_opt.is_none() {
                    let _ = sink.abort_quarantine().await;
                }

                let remote_owner = inv_item
                    .map(|i| i.remote_owner.clone())
                    .or_else(|| {
                        receipt
                            .provenance
                            .get("remoteOwner")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| job.creator_id.as_str().to_string());
                let object_kind = inv_item
                    .map(|i| i.object_kind.clone())
                    .or_else(|| {
                        receipt
                            .provenance
                            .get("objectKind")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "imported_item".to_string());
                let remote_id = inv_item
                    .map(|i| i.remote_id.clone())
                    .unwrap_or_else(|| receipt.remote_id.clone());

                let existing_mapping = match wctx
                    .persistence
                    .get_source_mapping_by_remote(
                        &job.scope,
                        &job.creator_id,
                        job.provider,
                        &remote_owner,
                        &object_kind,
                        &remote_id,
                    )
                    .await
                {
                    Ok(m) => m,
                    Err(err) => {
                        if let Some(qref) = &qref_opt {
                            let _ = wctx.media.cleanup_quarantine(&job.scope, qref).await;
                        }
                        return StepOutcome::TerminalFailure {
                            error: err,
                            observed_remote_state: None,
                        };
                    }
                };

                let now = wctx.clock.now_iso();
                let mut quarantine_asset_ids = existing_mapping
                    .as_ref()
                    .map(|m| m.quarantine_asset_ids.clone())
                    .unwrap_or_default();
                if let Some(aid_str) = receipt
                    .provenance
                    .get("quarantineAssetId")
                    .and_then(|v| v.as_str())
                    && let Ok(aid) = AssetId::try_new(aid_str.to_string())
                    && !quarantine_asset_ids.contains(&aid)
                {
                    quarantine_asset_ids.push(aid);
                } else if let Some(qref) = &qref_opt
                    && let Ok(aid) = AssetId::try_new(qref.clone())
                    && !quarantine_asset_ids.contains(&aid)
                {
                    quarantine_asset_ids.push(aid);
                }

                let (mapping_rec, cond) = if let Some(mut existing) = existing_mapping {
                    let prev_rev = existing.revision;
                    existing.last_seen_remote_revision = item.remote_revision.clone();
                    existing.last_imported_mode = import_mode;
                    existing.quarantine_asset_ids = quarantine_asset_ids;
                    existing.tombstoned = false;
                    existing.revision += 1;
                    existing.updated_at = now;
                    (existing, WriteCondition::ExactRevision(prev_rev))
                } else {
                    let work_id = WorkId::try_new(format!("work_{}", wctx.clock.new_uuid_v4()))
                        .expect("work id");
                    (
                        SourceMappingRecord {
                            scope: job.scope.clone(),
                            creator_id: job.creator_id.clone(),
                            provider: job.provider,
                            remote_owner,
                            object_kind,
                            remote_id: remote_id.clone(),
                            local_work_id: work_id,
                            last_seen_remote_revision: item.remote_revision.clone(),
                            last_imported_mode: import_mode,
                            quarantine_asset_ids,
                            tombstoned: false,
                            revision: 1,
                            updated_at: now,
                        },
                        WriteCondition::MustNotExist,
                    )
                };

                if let Err(err) = wctx
                    .persistence
                    .commit(vec![PersistenceWrite::PutInventory(
                        InventorySourceMapping::SourceMapping(mapping_rec),
                        cond,
                    )])
                    .await
                {
                    if let Some(qref) = &qref_opt {
                        let _ = wctx.media.cleanup_quarantine(&job.scope, qref).await;
                    }
                    return StepOutcome::TerminalFailure {
                        error: err,
                        observed_remote_state: None,
                    };
                }

                imported_remote_ids.push(remote_id);
                imported_count = idx + 1;
                last_confirmed_id = Some(item.item_id.as_str().to_string());
            }
            StepOutcome::RetryAfter {
                retry_after_seconds,
                reason_code,
                message,
                checkpoint,
            } => {
                let _ = sink.abort_quarantine().await;
                let cp = checkpoint.or_else(|| {
                    if idx > start_idx {
                        let mut state = BTreeMap::new();
                        state.insert("nextIndex".to_string(), serde_json::json!(idx));
                        Some(StepCheckpoint {
                            stage: NonEmptyString::try_new("selective_import").expect("literal"),
                            cursor: None,
                            uploaded_offset: None,
                            total_bytes: None,
                            ticket_ref: None,
                            last_confirmed_item: last_confirmed_id.clone(),
                            state,
                        })
                    } else {
                        None
                    }
                });
                return StepOutcome::RetryAfter {
                    retry_after_seconds,
                    reason_code,
                    message,
                    checkpoint: cp,
                };
            }
            StepOutcome::ContinueWithCheckpoint {
                mut checkpoint,
                next_due_after_seconds,
            } => {
                let _ = sink.abort_quarantine().await;
                checkpoint
                    .state
                    .entry("nextIndex".to_string())
                    .or_insert_with(|| serde_json::json!(idx));
                if checkpoint.last_confirmed_item.is_none() {
                    checkpoint.last_confirmed_item = last_confirmed_id.clone();
                }
                return StepOutcome::ContinueWithCheckpoint {
                    checkpoint,
                    next_due_after_seconds,
                };
            }
            other => {
                let _ = sink.abort_quarantine().await;
                return other;
            }
        }
    }

    let mut provenance = BTreeMap::new();
    provenance.insert(
        "importedCount".to_string(),
        serde_json::json!(imported_count),
    );
    provenance.insert(
        "importedRemoteIds".to_string(),
        serde_json::json!(imported_remote_ids),
    );
    StepOutcome::CompletedWithReceipt {
        receipt: ExecutionReceiptDraft {
            remote_id: format!("import:{}:{}", inventory_id.as_str(), imported_count),
            remote_version: None,
            observed_remote_state: RemoteState::Private,
            observed_visibility: VisibilityLevel::Private,
            verified_at: wctx.clock.now_iso(),
            disposition: ReceiptDisposition::Succeeded,
            provenance,
        },
    }
}

async fn commit_inventory_page(
    wctx: &WorkerContext<'_>,
    job: &AttemptOutboxLease,
    inventory_id: &ubeeq_integration_contracts::InventoryId,
    page: &ubeeq_integration_contracts::InventorySnapshotPage,
) -> Result<(), IntegrationError> {
    let Some(mut snap) = wctx
        .persistence
        .get_inventory(&job.scope, inventory_id)
        .await?
    else {
        return Ok(());
    };
    let prev_rev = snap.revision;
    let mut writes = Vec::new();
    let base_pos = snap.item_count;
    for (idx, item) in page.items.iter().enumerate() {
        let item_id = InventoryItemId::try_new(format!(
            "{}_{}",
            inventory_id.as_str(),
            base_pos + idx as u64 + 1
        ))
        .expect("item id");
        let rec = crate::records::InventoryItemRecord {
            scope: job.scope.clone(),
            id: item_id,
            inventory_id: inventory_id.clone(),
            connection_id: job.connection_id.clone(),
            remote_id: item.remote_id.clone(),
            remote_owner: item.remote_owner.clone(),
            object_kind: item.object_kind.clone(),
            parent_remote_id: item.parent_remote_id.clone(),
            title: item.title.clone(),
            remote_revision: item.remote_revision.clone(),
            import_mode: item.suggested_import_mode,
            tombstoned: item.tombstoned,
            metadata: item.metadata.clone(),
            position: base_pos + idx as u64,
        };
        writes.push(PersistenceWrite::PutInventory(
            crate::records::InventorySourceMapping::Item(rec),
            WriteCondition::MustNotExist,
        ));
    }
    snap.committed_cursor = page.next_cursor.clone();
    if page.watermark_at.is_some() {
        snap.watermark_at = page.watermark_at.clone();
    }
    snap.item_count += page.items.len() as u64;
    snap.status = if page.next_cursor.is_some() {
        JobState::Running
    } else {
        JobState::Succeeded
    };
    snap.revision += 1;
    snap.updated_at = wctx.clock.now_iso();
    writes.push(PersistenceWrite::PutInventory(
        crate::records::InventorySourceMapping::Snapshot(snap),
        WriteCondition::ExactRevision(prev_rev),
    ));
    wctx.persistence.commit(writes).await
}

async fn commit_step_outcome(
    wctx: &WorkerContext<'_>,
    job: &mut AttemptOutboxLease,
    conn: &ConnectionGrantRecord,
    lease_cond: WriteCondition,
    outcome: StepOutcome,
    from_state: JobState,
    req_id: &RequestId,
) -> Result<JobDetail, IntegrationError> {
    let now = wctx.clock.now_iso();
    let transition = apply_step_outcome(job, &outcome);
    let outcome_kind = outcome.kind();

    let mut writes = Vec::new();
    job.last_outcome = Some(outcome_kind);
    job.remote_state = transition.new_remote_state;
    if transition.clear_unreconciled_attempt {
        job.has_unreconciled_submission_attempt = false;
    }

    match &outcome {
        StepOutcome::CompletedWithReceipt { receipt } => {
            let rcp_id =
                ReceiptId::try_new(format!("rcp_{}", wctx.clock.new_uuid_v4())).expect("rcp");
            let rcp = ReceiptRecord {
                scope: job.scope.clone(),
                id: rcp_id.clone(),
                job_id: job.job_id.clone(),
                connection_id: job.connection_id.clone(),
                creator_id: job.creator_id.clone(),
                provider: job.provider,
                operation: job.operation.clone(),
                work_id: job.work_id.clone(),
                remote_id: receipt.remote_id.clone(),
                remote_version: receipt.remote_version.clone(),
                observed_remote_state: receipt.observed_remote_state,
                observed_visibility: receipt.observed_visibility,
                verified_at: receipt.verified_at.clone(),
                provenance: receipt.provenance.clone(),
                revision: 1,
            };
            job.receipt_id = Some(rcp_id);
            job.safe_error = None;
            job.next_action = None;
            writes.push(PersistenceWrite::PutReceiptAndEvent(
                ReceiptAndEventInbox::Receipt(rcp),
                WriteCondition::MustNotExist,
            ));
        }
        StepOutcome::ContinueWithCheckpoint { checkpoint, .. } => {
            job.checkpoint = Some(checkpoint.clone());
            if let Some(off) = checkpoint.uploaded_offset {
                job.last_confirmed_offset = Some(off);
            }
            if let Some(secs) = transition.next_due_after_seconds {
                job.next_due_at =
                    add_seconds_to_iso(now.as_str(), i64::try_from(secs).unwrap_or(i64::MAX));
            }
        }
        StepOutcome::RetryAfter {
            reason_code,
            message,
            checkpoint,
            ..
        } => {
            if let Some(cp) = checkpoint {
                job.checkpoint = Some(cp.clone());
            }
            if let Some(secs) = transition.next_due_after_seconds {
                job.next_due_at =
                    add_seconds_to_iso(now.as_str(), i64::try_from(secs).unwrap_or(i64::MAX));
            }
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                true,
                req_id.clone(),
                Some("retry_wait".to_string()),
            ));
            job.next_action = Some("wait_for_retry".to_string());
        }
        StepOutcome::ReconnectRequired {
            reason_code,
            message,
            ..
        } => {
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                Some("reconnect".to_string()),
            ));
            job.next_action = Some("reconnect".to_string());
        }
        StepOutcome::PolicyBlocked {
            reason_code,
            message,
            remediation,
        } => {
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                remediation.clone(),
            ));
            job.next_action = remediation
                .clone()
                .or_else(|| Some("review_policy".to_string()));
        }
        StepOutcome::UncertainOutcome {
            reason_code,
            message,
            reconciliation_hint,
        } => {
            job.reconciliation_hint = reconciliation_hint.clone().or_else(|| {
                Some(ReconciliationHint {
                    remote_id: None,
                    ticket_ref: None,
                    provider_idempotency_key: job.provider_idempotency_key.clone(),
                    last_confirmed_offset: job.last_confirmed_offset,
                })
            });
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                Some("reconcile".to_string()),
            ));
            job.next_action = Some("reconcile".to_string());
        }
        StepOutcome::TerminalFailure { error, .. } => {
            job.safe_error = Some(IntegrationError::new(
                error.code.as_str(),
                redact_sensitive_text(error.message.as_str()),
                false,
                req_id.clone(),
                error.next_action.clone(),
            ));
            job.next_action = error.next_action.clone();
        }
    }

    job.state = transition.new_state;
    job.lease_owner = None;
    job.lease_expires_at = None;
    job.updated_at = now.clone();
    job.revision += 1;

    let proj = IntegrationJobSummary {
        scope: job.scope.clone(),
        id: job.job_id.clone(),
        integration_account_id: job.connection_id.clone(),
        operation: job.operation.clone(),
        state: IntegrationJobSummary::projected_state(job.state).to_string(),
        revision: job.revision,
    };
    writes.push(PersistenceWrite::PutJobAndLease(job.clone(), lease_cond));
    writes.push(PersistenceWrite::PutJobProjection(
        proj,
        WriteCondition::Unconditional,
    ));

    wctx.persistence.commit(writes).await?;

    wctx.telemetry.record_transition(TransitionTelemetryEvent {
        correlation_id: req_id.clone(),
        product_code: job.scope.product_code,
        cell_id: job.scope.cell_id.clone(),
        provider: job.provider,
        operation: job.operation.clone(),
        registration_mode: conn.registration_mode,
        attempt: job.attempt,
        from_state,
        to_state: job.state,
        remote_state: job.remote_state,
        duration_ms: 0,
        outcome_kind: Some(outcome_kind),
        safe_reason_code: job.safe_error.as_ref().map(|e| e.code.as_str().to_string()),
    });

    // If in-flight cancellation reached a checkpoint boundary, reconcile immediately
    if job.state == JobState::CancelRequested {
        return reconcile_uncertain_job(wctx, &job.scope, &job.job_id, "cancel-boundary").await;
    }

    Ok(job_detail_from_record(job))
}

#[allow(clippy::too_many_arguments)]
async fn finish_job_blocked(
    wctx: &WorkerContext<'_>,
    job: &mut AttemptOutboxLease,
    lease_cond: WriteCondition,
    code: &str,
    message: &str,
    next_action: Option<String>,
    from_state: JobState,
    req_id: &RequestId,
) -> Result<JobDetail, IntegrationError> {
    let err = IntegrationError::new(
        code,
        redact_sensitive_text(message),
        false,
        req_id.clone(),
        next_action.clone(),
    );
    job.state = JobState::RequiresAction;
    job.last_outcome = Some(StepOutcomeKind::PolicyBlocked);
    job.safe_error = Some(err);
    job.next_action = next_action;
    job.lease_owner = None;
    job.lease_expires_at = None;
    job.has_unreconciled_submission_attempt = false;
    job.updated_at = wctx.clock.now_iso();
    job.revision += 1;

    let proj = IntegrationJobSummary {
        scope: job.scope.clone(),
        id: job.job_id.clone(),
        integration_account_id: job.connection_id.clone(),
        operation: job.operation.clone(),
        state: IntegrationJobSummary::projected_state(job.state).to_string(),
        revision: job.revision,
    };
    wctx.persistence
        .commit(vec![
            PersistenceWrite::PutJobAndLease(job.clone(), lease_cond),
            PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
        ])
        .await?;
    wctx.telemetry.record_transition(TransitionTelemetryEvent {
        correlation_id: req_id.clone(),
        product_code: job.scope.product_code,
        cell_id: job.scope.cell_id.clone(),
        provider: job.provider,
        operation: job.operation.clone(),
        registration_mode: ubeeq_integration_contracts::RegistrationMode::ManagedUbeeqApp,
        attempt: job.attempt,
        from_state,
        to_state: job.state,
        remote_state: job.remote_state,
        duration_ms: 0,
        outcome_kind: Some(StepOutcomeKind::PolicyBlocked),
        safe_reason_code: Some(code.to_string()),
    });
    Ok(job_detail_from_record(job))
}

async fn finish_job_failed(
    wctx: &WorkerContext<'_>,
    job: &mut AttemptOutboxLease,
    lease_cond: WriteCondition,
    err: IntegrationError,
    from_state: JobState,
    req_id: &RequestId,
) -> Result<JobDetail, IntegrationError> {
    let safe_err = IntegrationError::new(
        err.code.as_str(),
        redact_sensitive_text(err.message.as_str()),
        err.retryable,
        err.request_id.clone(),
        err.next_action.clone(),
    );
    job.state = JobState::Failed;
    job.last_outcome = Some(StepOutcomeKind::TerminalFailure);
    job.next_action = safe_err.next_action.clone();
    job.safe_error = Some(safe_err);
    job.lease_owner = None;
    job.lease_expires_at = None;
    job.has_unreconciled_submission_attempt = false;
    job.updated_at = wctx.clock.now_iso();
    job.revision += 1;

    let proj = IntegrationJobSummary {
        scope: job.scope.clone(),
        id: job.job_id.clone(),
        integration_account_id: job.connection_id.clone(),
        operation: job.operation.clone(),
        state: IntegrationJobSummary::projected_state(job.state).to_string(),
        revision: job.revision,
    };
    wctx.persistence
        .commit(vec![
            PersistenceWrite::PutJobAndLease(job.clone(), lease_cond),
            PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
        ])
        .await?;
    wctx.telemetry.record_transition(TransitionTelemetryEvent {
        correlation_id: req_id.clone(),
        product_code: job.scope.product_code,
        cell_id: job.scope.cell_id.clone(),
        provider: job.provider,
        operation: job.operation.clone(),
        registration_mode: ubeeq_integration_contracts::RegistrationMode::ManagedUbeeqApp,
        attempt: job.attempt,
        from_state,
        to_state: job.state,
        remote_state: job.remote_state,
        duration_ms: 0,
        outcome_kind: Some(StepOutcomeKind::TerminalFailure),
        safe_reason_code: Some(err.code.as_str().to_string()),
    });
    Ok(job_detail_from_record(job))
}

/// Reconciles an `Uncertain`, `Verifying`, `CancelRequested`, or unreconciled `RequiresAction` job
/// by calling ONLY `reconcile_step` (NEVER `execute_step`).
pub async fn reconcile_uncertain_job(
    wctx: &WorkerContext<'_>,
    scope: &ScopeKey,
    job_id: &JobId,
    worker_id: &str,
) -> Result<JobDetail, IntegrationError> {
    reconcile_uncertain_job_with_idempotency(wctx, scope, job_id, worker_id, None).await
}

pub(crate) async fn reconcile_uncertain_job_with_idempotency(
    wctx: &WorkerContext<'_>,
    scope: &ScopeKey,
    job_id: &JobId,
    worker_id: &str,
    idempotency: Option<(&ActorContext, &str, &str, String)>,
) -> Result<JobDetail, IntegrationError> {
    let req_id = RequestId::try_new(format!("req_rec_{}", wctx.clock.new_uuid_v4())).expect("req");
    let mut job = wctx
        .persistence
        .get_job(scope, job_id)
        .await?
        .ok_or_else(|| IntegrationError::not_found("NOT_FOUND", "Job not found", req_id.clone()))?;

    let can_reconcile = matches!(
        job.state,
        JobState::Uncertain | JobState::CancelRequested | JobState::Verifying
    ) || (job.state == JobState::RequiresAction
        && (job.has_unreconciled_submission_attempt || job.receipt_id.is_some()));
    if !can_reconcile {
        return Err(IntegrationError::conflict(
            "INVALID_STATE_TRANSITION",
            format!(
                "Job in state '{}' does not need reconciliation",
                job.state.as_str()
            ),
            req_id,
            None,
        ));
    }

    let rec_now = wctx.clock.now_iso();
    if job.state == JobState::CancelRequested
        && job
            .lease_expires_at
            .as_ref()
            .is_some_and(|exp| iso_gt(exp.as_str(), rec_now.as_str()))
    {
        return Err(IntegrationError::conflict(
            "LEASE_HELD",
            "Job lease is currently held by an active worker",
            req_id,
            None,
        ));
    }

    let initial_state = job.state;
    let was_cancel_requested = job.cancel_requested || job.state == JobState::CancelRequested;
    let prev_rev = job.revision;
    job.fence_token += 1;
    job.lease_owner = Some(worker_id.to_string());
    job.lease_expires_at = Some(add_seconds_to_iso(wctx.clock.now_iso().as_str(), 60));
    job.revision += 1;
    let lease_cond = WriteCondition::ActiveLease {
        fence_token: job.fence_token,
        lease_owner: worker_id.to_string(),
    };
    wctx.persistence
        .commit(vec![PersistenceWrite::PutJobAndLease(
            job.clone(),
            WriteCondition::ExactRevision(prev_rev),
        )])
        .await?;

    let conn = wctx
        .persistence
        .get_connection(scope, &job.connection_id)
        .await?
        .ok_or_else(|| {
            IntegrationError::not_found("NOT_FOUND", "Connection not found", req_id.clone())
        })?;
    let provider_adapter = wctx.registry.get(job.provider).ok_or_else(|| {
        IntegrationError::unprocessable_entity(
            "PROVIDER_NOT_REGISTERED",
            "Provider not registered",
            req_id.clone(),
        )
    })?;

    let auth_header = resolve_auth_header(wctx.secrets, scope, &conn).await?;
    let host_policy = build_host_policy(
        provider_adapter.descriptor(),
        conn.instance_url.as_deref(),
        wctx.allow_http_local_test,
    );
    let bridge = AuthorizedHttpBridge::new(Arc::clone(&wctx.http), host_policy, auth_header);
    let step_ctx = AuthorizedStepContext {
        product_code: scope.product_code,
        tenant_id: scope.tenant_id.clone(),
        creator_id: job.creator_id.clone(),
        cell_id: scope.cell_id.clone(),
        connection_id: job.connection_id.clone(),
        registration_mode: conn.registration_mode,
        instance_url: conn.instance_url.clone(),
        granted_scopes: conn.granted_scopes.clone(),
        actor_id: ActorId::try_new(format!("reconciler:{}", job.creator_id)).expect("actor"),
        correlation_id: req_id.clone(),
        attempt: job.attempt,
        provider_idempotency_key: job.provider_idempotency_key.clone().unwrap_or_default(),
        cancel_requested: was_cancel_requested,
        http: &bridge,
    };

    let outcome = match &job.payload_kind {
        JobPayloadKind::Operation { operation, .. } => {
            let pub_adapter = provider_adapter.publication().ok_or_else(|| {
                IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "Provider missing PublicationAdapter",
                    req_id.clone(),
                )
            })?;
            pub_adapter
                .reconcile_step(
                    &step_ctx,
                    operation,
                    job.reconciliation_hint.as_ref(),
                    job.checkpoint.as_ref(),
                )
                .await
        }
        _ => StepOutcome::TerminalFailure {
            error: IntegrationError::bad_request(
                "RECONCILE_UNAVAILABLE",
                "Payload kind cannot be reconciled remotely",
                req_id.clone(),
            ),
            observed_remote_state: Some(RemoteState::Unknown),
        },
    };

    let now = wctx.clock.now_iso();
    let transition = apply_reconcile_outcome(was_cancel_requested, &outcome);
    let mut writes = Vec::new();
    let staying_verifying = initial_state == JobState::Verifying
        && matches!(
            outcome,
            StepOutcome::RetryAfter { .. }
                | StepOutcome::ContinueWithCheckpoint { .. }
                | StepOutcome::UncertainOutcome { .. }
        );
    job.state = if staying_verifying {
        JobState::Verifying
    } else {
        transition.new_state
    };
    job.remote_state = if staying_verifying {
        RemoteState::Processing
    } else {
        transition.new_remote_state
    };
    job.last_outcome = Some(outcome.kind());
    if transition.clear_unreconciled_attempt {
        job.has_unreconciled_submission_attempt = false;
    }

    match &outcome {
        StepOutcome::CompletedWithReceipt { receipt } => {
            let rcp_id =
                ReceiptId::try_new(format!("rcp_{}", wctx.clock.new_uuid_v4())).expect("rcp");
            let rcp = ReceiptRecord {
                scope: job.scope.clone(),
                id: rcp_id.clone(),
                job_id: job.job_id.clone(),
                connection_id: job.connection_id.clone(),
                creator_id: job.creator_id.clone(),
                provider: job.provider,
                operation: job.operation.clone(),
                work_id: job.work_id.clone(),
                remote_id: receipt.remote_id.clone(),
                remote_version: receipt.remote_version.clone(),
                observed_remote_state: receipt.observed_remote_state,
                observed_visibility: receipt.observed_visibility,
                verified_at: receipt.verified_at.clone(),
                provenance: receipt.provenance.clone(),
                revision: 1,
            };
            job.receipt_id = Some(rcp_id);
            job.safe_error = None;
            job.next_action = None;
            writes.push(PersistenceWrite::PutReceiptAndEvent(
                ReceiptAndEventInbox::Receipt(rcp),
                WriteCondition::MustNotExist,
            ));
        }
        StepOutcome::ContinueWithCheckpoint { checkpoint, .. } => {
            job.checkpoint = Some(checkpoint.clone());
            if let Some(off) = checkpoint.uploaded_offset {
                job.last_confirmed_offset = Some(off);
            }
            if let Some(secs) = transition.next_due_after_seconds {
                job.next_due_at =
                    add_seconds_to_iso(now.as_str(), i64::try_from(secs).unwrap_or(i64::MAX));
            }
        }
        StepOutcome::RetryAfter {
            reason_code,
            message,
            checkpoint,
            ..
        } => {
            if let Some(cp) = checkpoint {
                job.checkpoint = Some(cp.clone());
            }
            if let Some(secs) = transition.next_due_after_seconds {
                job.next_due_at =
                    add_seconds_to_iso(now.as_str(), i64::try_from(secs).unwrap_or(i64::MAX));
            }
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                true,
                req_id.clone(),
                Some("reconcile".to_string()),
            ));
            job.next_action = Some("reconcile".to_string());
        }
        StepOutcome::ReconnectRequired {
            reason_code,
            message,
            ..
        } => {
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                Some("reconnect".to_string()),
            ));
            job.next_action = Some("reconnect".to_string());
        }
        StepOutcome::PolicyBlocked {
            reason_code,
            message,
            remediation,
        } => {
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                remediation.clone(),
            ));
            job.next_action = remediation
                .clone()
                .or_else(|| Some("review_policy".to_string()));
        }
        StepOutcome::UncertainOutcome {
            reason_code,
            message,
            reconciliation_hint,
        } => {
            if let Some(hint) = reconciliation_hint {
                job.reconciliation_hint = Some(hint.clone());
            }
            job.safe_error = Some(IntegrationError::new(
                reason_code.as_str(),
                redact_sensitive_text(message),
                false,
                req_id.clone(),
                Some("reconcile".to_string()),
            ));
            job.next_action = Some("reconcile".to_string());
        }
        StepOutcome::TerminalFailure { error, .. } => {
            if was_cancel_requested {
                job.safe_error = None;
                job.next_action = None;
            } else {
                job.safe_error = Some(IntegrationError::new(
                    error.code.as_str(),
                    redact_sensitive_text(error.message.as_str()),
                    false,
                    req_id.clone(),
                    error.next_action.clone(),
                ));
                job.next_action = error.next_action.clone();
            }
        }
    }

    job.lease_owner = None;
    job.lease_expires_at = None;
    job.updated_at = now.clone();
    job.revision += 1;

    let proj = IntegrationJobSummary {
        scope: job.scope.clone(),
        id: job.job_id.clone(),
        integration_account_id: job.connection_id.clone(),
        operation: job.operation.clone(),
        state: IntegrationJobSummary::projected_state(job.state).to_string(),
        revision: job.revision,
    };
    let detail = job_detail_from_record(&job);
    writes.push(PersistenceWrite::PutJobAndLease(job, lease_cond));
    writes.push(PersistenceWrite::PutJobProjection(
        proj,
        WriteCondition::Unconditional,
    ));

    if let Some((ctx, route_key, idem_key, request_digest)) = idempotency {
        let mut headers = BTreeMap::new();
        headers.insert("ETag".to_string(), format!("\"rev:{}\"", detail.revision));
        headers.insert(
            "Location".to_string(),
            format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                detail.job_id.as_str()
            ),
        );
        let body_json = serde_json::to_value(&detail).map_err(|e| {
            IntegrationError::service_unavailable(
                "SERIALIZE_ERROR",
                e.to_string(),
                ctx.request_id.clone(),
            )
        })?;
        writes.push(PersistenceWrite::PutIdempotency(
            crate::records::IdempotencyRecord {
                scope: ctx.scope.clone(),
                creator_id: ctx.creator_id.clone(),
                actor_id: ctx.actor_id.clone(),
                route_key: route_key.to_string(),
                idempotency_key: idem_key.to_string(),
                request_digest,
                response_status: 202,
                response_headers: headers,
                response_body_json: body_json,
                created_at: now.clone(),
                expires_at: add_seconds_to_iso(now.as_str(), 86_400),
            },
            WriteCondition::MustNotExist,
        ));
    }

    wctx.persistence.commit(writes).await?;

    Ok(detail)
}

pub async fn scan_and_run_due_jobs(
    wctx: &WorkerContext<'_>,
    scope: &ScopeKey,
    worker_id: &str,
    lease_duration_seconds: u64,
    limit: u32,
) -> Result<Vec<JobDetail>, IntegrationError> {
    let now_iso = wctx.clock.now_iso();
    let jobs = wctx
        .persistence
        .list_due_jobs(scope, now_iso.as_str(), limit)
        .await?;
    let mut results = Vec::new();
    for job in jobs {
        let res = if matches!(job.state, JobState::Uncertain | JobState::Verifying) {
            reconcile_uncertain_job(wctx, scope, &job.job_id, worker_id).await
        } else {
            claim_and_execute_job(wctx, scope, &job.job_id, worker_id, lease_duration_seconds).await
        };
        if let Ok(detail) = res {
            results.push(detail);
        }
    }
    Ok(results)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookIngestResult {
    pub deduplicated: bool,
    pub echo_suppressed: bool,
    pub hint_reconciled: bool,
    pub delivery_id: ubeeq_integration_contracts::DeliveryId,
    pub received_at: IsoTimestamp,
}

async fn resolve_webhook_candidate_secrets(
    wctx: &WorkerContext<'_>,
    conn: &ConnectionGrantRecord,
    provider: TargetProviderSlug,
) -> Vec<Vec<u8>> {
    let mut candidates = Vec::new();
    if let Some(secret_ref) = &conn.secret_ref
        && let Ok(raw_secret) = wctx.secrets.get_secret(&conn.scope, secret_ref).await
        && let Ok(payload) = serde_json::from_slice::<SecretPayload>(&raw_secret)
    {
        if let Some(wh) = payload.webhook_secret {
            candidates.push(wh.into_bytes());
        }
        if let Some(cs) = payload.client_secret {
            candidates.push(cs.into_bytes());
        }
    }
    if let Some(app_id) = &conn.application_id
        && let Ok(Some(app)) = wctx.persistence.get_application(&conn.scope, app_id).await
        && let Ok(raw_app) = wctx.secrets.get_secret(&conn.scope, &app.secret_ref).await
        && let Ok(payload) = serde_json::from_slice::<SecretPayload>(&raw_app)
    {
        if let Some(wh) = payload.webhook_secret {
            candidates.push(wh.into_bytes());
        }
        if let Some(cs) = payload.client_secret {
            candidates.push(cs.into_bytes());
        }
    }
    if conn.registration_mode == RegistrationMode::ManagedUbeeqApp
        && let Ok(managed) = wctx
            .secrets
            .resolve_managed_app_secret(&conn.scope, provider)
            .await
    {
        candidates.push(managed.client_secret.into_bytes());
    }
    if candidates.is_empty() {
        candidates.push(Vec::new());
    }
    candidates
}

/// Verifies, deduplicates, isolates (`test_mode` vs `live`), orders by `provider_revision`,
/// and suppresses echo events for inbound provider webhooks.
pub async fn ingest_webhook(
    wctx: &WorkerContext<'_>,
    provider: TargetProviderSlug,
    raw_bytes: &[u8],
    headers: &BTreeMap<String, String>,
    installation_hint: Option<&str>,
    test_mode: bool,
) -> Result<WebhookIngestResult, IntegrationError> {
    let req_id = RequestId::try_new(format!("req_wh_{}", wctx.clock.new_uuid_v4())).expect("req");
    let now = wctx.clock.now_iso();

    if raw_bytes.len() > MAX_WEBHOOK_BYTES {
        return Err(IntegrationError::bad_request(
            "PAYLOAD_TOO_LARGE",
            "Webhook payload exceeded 1 MiB limit",
            req_id,
        ));
    }

    let installation_id = installation_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            IntegrationError::bad_request(
                "MISSING_INSTALLATION_ID",
                "Webhook must identify registered installation without trusting unsigned payload",
                req_id.clone(),
            )
        })?;

    let provider_adapter = wctx.registry.get(provider).ok_or_else(|| {
        IntegrationError::not_found("NOT_FOUND", "Unknown webhook provider", req_id.clone())
    })?;
    let event_adapter = provider_adapter.events().ok_or_else(|| {
        IntegrationError::unprocessable_entity(
            "UNSUPPORTED_OPERATION",
            "Provider does not support webhook events",
            req_id.clone(),
        )
    })?;

    // Look up registered connections matching (provider, installation_id, test_mode)
    let conns = wctx
        .persistence
        .list_connections_by_installation(provider, installation_id, test_mode)
        .await?;
    if conns.is_empty() {
        return Err(IntegrationError::not_found(
            "INSTALLATION_NOT_FOUND",
            "No registered active connection for installation and mode",
            req_id,
        ));
    }

    let mut matched: Option<(&ConnectionGrantRecord, WebhookVerificationResult)> = None;
    let mut matched_keys: BTreeSet<(ScopeKey, ubeeq_integration_contracts::ConnectionId)> =
        BTreeSet::new();
    let mut last_err: Option<IntegrationError> = None;

    for candidate in &conns {
        let secrets = resolve_webhook_candidate_secrets(wctx, candidate, provider).await;
        let mut candidate_verified: Option<WebhookVerificationResult> = None;
        for secret in secrets {
            match event_adapter.verify_and_parse_webhook(raw_bytes, headers, &secret) {
                Ok(WebhookVerificationResult::HintRequiresAuthenticatedRead {
                    delivery_id,
                    remote_id,
                    test_mode: hint_test_mode,
                }) => {
                    if conns.len() > 1 {
                        wctx.telemetry.emit_security_alert(
                            SecurityAlertKind::CrossTenantAccessAttempt,
                            &candidate.scope,
                            "Ambiguous webhook installation matched multiple scoped connections for unsigned hint",
                        );
                        return Err(IntegrationError::conflict(
                            "AMBIGUOUS_INSTALLATION",
                            "Multiple scoped connections share installation_id for unsigned hint",
                            req_id,
                            None,
                        ));
                    }
                    candidate_verified =
                        Some(WebhookVerificationResult::HintRequiresAuthenticatedRead {
                            delivery_id,
                            remote_id,
                            test_mode: hint_test_mode,
                        });
                    break;
                }
                Ok(v) => {
                    candidate_verified = Some(v);
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }
        if let Some(v) = candidate_verified
            && matched_keys.insert((candidate.scope.clone(), candidate.id.clone()))
        {
            if matched.is_some() {
                wctx.telemetry.emit_security_alert(
                    SecurityAlertKind::CrossTenantAccessAttempt,
                    &candidate.scope,
                    "Ambiguous webhook installation matched multiple scoped connections",
                );
                return Err(IntegrationError::conflict(
                    "AMBIGUOUS_INSTALLATION",
                    "Multiple scoped connections matched webhook verification for installation_id",
                    req_id,
                    None,
                ));
            }
            matched = Some((candidate, v));
        }
    }

    let Some((conn, verification)) = matched else {
        let err = last_err.unwrap_or_else(|| {
            IntegrationError::unauthorized(
                "WEBHOOK_SIGNATURE_INVALID",
                "Webhook signature verification failed",
                req_id.clone(),
            )
        });
        wctx.telemetry.emit_security_alert(
            SecurityAlertKind::WebhookSignatureRejected,
            &conns[0].scope,
            err.message.as_str(),
        );
        return Err(err);
    };

    let (events, hint_only, hint_remote_id) = match verification {
        WebhookVerificationResult::VerifiedEvents(evts) => (evts, false, None),
        WebhookVerificationResult::HintRequiresAuthenticatedRead {
            delivery_id,
            remote_id,
            test_mode: hint_test_mode,
        } => {
            if hint_test_mode != test_mode {
                return Err(IntegrationError::forbidden(
                    "TEST_MODE_MISMATCH",
                    "Hint test_mode mismatch",
                    req_id,
                ));
            }
            let dedup_key = delivery_id
                .clone()
                .unwrap_or_else(|| format!("hint:{}", sha256_hex(raw_bytes)));
            if wctx
                .persistence
                .get_inbox_event(
                    &conn.scope,
                    provider,
                    installation_id,
                    test_mode,
                    &dedup_key,
                )
                .await?
                .is_some()
            {
                return Ok(WebhookIngestResult {
                    deduplicated: true,
                    echo_suppressed: false,
                    hint_reconciled: false,
                    delivery_id: ubeeq_integration_contracts::DeliveryId::try_new(dedup_key)
                        .expect("id"),
                    received_at: now,
                });
            }
            // Perform authenticated read via ConnectionAdapter before ANY state mutation
            let conn_adapter = provider_adapter.connection().ok_or_else(|| {
                IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    "ConnectionAdapter required for authenticated read",
                    req_id.clone(),
                )
            })?;
            let auth_header = resolve_auth_header(wctx.secrets, &conn.scope, conn).await?;
            let host_policy = build_host_policy(
                provider_adapter.descriptor(),
                conn.instance_url.as_deref(),
                wctx.allow_http_local_test,
            );
            let bridge =
                AuthorizedHttpBridge::new(Arc::clone(&wctx.http), host_policy, auth_header);
            let step_ctx = AuthorizedStepContext {
                product_code: conn.scope.product_code,
                tenant_id: conn.scope.tenant_id.clone(),
                creator_id: conn.owner_creator_id.clone(),
                cell_id: conn.scope.cell_id.clone(),
                connection_id: conn.id.clone(),
                registration_mode: conn.registration_mode,
                instance_url: conn.instance_url.clone(),
                granted_scopes: conn.granted_scopes.clone(),
                actor_id: ActorId::try_new("webhook:hint_reader").expect("actor"),
                correlation_id: req_id.clone(),
                attempt: 1,
                provider_idempotency_key: dedup_key.clone(),
                cancel_requested: false,
                http: &bridge,
            };
            let inspection = conn_adapter.inspect_connection(&step_ctx).await?;
            let synthesized = NormalizedProviderEvent {
                delivery_id: Some(dedup_key),
                event_type: format!("authenticated_read:{:?}", inspection.health),
                remote_id: remote_id.clone(),
                remote_version: None,
                observed_remote_state: None,
                provider_revision: None,
                occurred_at: now.clone(),
                test_mode,
                payload: BTreeMap::new(),
            };
            (vec![synthesized], true, remote_id)
        }
    };

    let mut echo_suppressed_any = false;
    let mut all_deduplicated = !events.is_empty();
    let mut primary_delivery_id = None;
    let mut writes = Vec::new();
    let mut seen_in_batch = BTreeSet::new();
    let mut pending_receipts: BTreeMap<ReceiptId, (ReceiptRecord, u64)> = BTreeMap::new();

    for ev in events {
        if ev.test_mode != test_mode {
            return Err(IntegrationError::forbidden(
                "TEST_MODE_MISMATCH",
                "Event test_mode does not match registered installation mode",
                req_id,
            ));
        }
        let dedup_key = ev
            .delivery_id
            .clone()
            .unwrap_or_else(|| format!("sha256:{}", sha256_hex(raw_bytes)));
        let delivery_id =
            ubeeq_integration_contracts::DeliveryId::try_new(dedup_key.clone()).expect("deliv");
        if primary_delivery_id.is_none() {
            primary_delivery_id = Some(delivery_id.clone());
        }

        if !seen_in_batch.insert(dedup_key.clone())
            || wctx
                .persistence
                .get_inbox_event(
                    &conn.scope,
                    provider,
                    installation_id,
                    test_mode,
                    &dedup_key,
                )
                .await?
                .is_some()
        {
            continue;
        }
        all_deduplicated = false;

        let mut is_echo = false;
        if let Some(rem_id) = ev.remote_id.as_deref().or(hint_remote_id.as_deref())
            && let Some(mut rcp) = wctx
                .persistence
                .get_receipt_by_remote(&conn.scope, provider, rem_id)
                .await?
        {
            let orig_rev = pending_receipts
                .get(&rcp.id)
                .map(|(cached, orig)| {
                    rcp = cached.clone();
                    *orig
                })
                .unwrap_or(rcp.revision);
            let detail = ReceiptDetail {
                id: rcp.id.clone(),
                provider: rcp.provider,
                operation: rcp.operation.clone(),
                remote_id: rcp.remote_id.clone(),
                remote_version: rcp.remote_version.clone(),
                observed_remote_state: rcp.observed_remote_state,
                observed_visibility: rcp.observed_visibility,
                verified_at: rcp.verified_at.clone(),
            };
            if event_adapter.is_echo_of_receipt(&ev, &detail) {
                is_echo = true;
                echo_suppressed_any = true;
            } else if let Some(obs_state) = ev.observed_remote_state {
                // Apply monotonic update when event carries newer revision or no revision check needed
                let stale = ev
                    .provider_revision
                    .zip(
                        rcp.provenance
                            .get("providerRevision")
                            .and_then(|v| v.as_u64()),
                    )
                    .is_some_and(|(incoming, existing)| incoming <= existing);
                if !stale {
                    rcp.observed_remote_state = obs_state;
                    if let Some(rv) = &ev.remote_version {
                        rcp.remote_version = Some(rv.clone());
                    }
                    if let Some(pr) = ev.provider_revision {
                        rcp.provenance
                            .insert("providerRevision".to_string(), serde_json::json!(pr));
                    }
                    rcp.revision += 1;
                    pending_receipts.insert(rcp.id.clone(), (rcp, orig_rev));
                }
            }
        }

        writes.push(PersistenceWrite::PutReceiptAndEvent(
            ReceiptAndEventInbox::WebhookInbox(WebhookInboxRecord {
                scope: conn.scope.clone(),
                delivery_id: delivery_id.clone(),
                provider,
                installation_id: installation_id.to_string(),
                test_mode,
                dedup_key,
                signature_verified: !hint_only,
                hint_only,
                provider_revision: ev.provider_revision,
                echo_suppressed: is_echo,
                processed_at: Some(now.clone()),
                received_at: now.clone(),
            }),
            WriteCondition::MustNotExist,
        ));

        writes.push(PersistenceWrite::PutReceiptAndEvent(
            ReceiptAndEventInbox::Activity(ActivityEventRecord {
                scope: conn.scope.clone(),
                id: EventId::try_new(format!("evt_{}", wctx.clock.new_uuid_v4())).expect("evt"),
                connection_id: conn.id.clone(),
                creator_id: conn.owner_creator_id.clone(),
                event_type: ev.event_type.clone(),
                summary: if is_echo {
                    format!("Suppressed echo webhook {}", ev.event_type)
                } else if hint_only {
                    format!("Verified hint via authenticated read {}", ev.event_type)
                } else {
                    format!("Processed inbound webhook {}", ev.event_type)
                },
                occurred_at: ev.occurred_at.clone(),
                safe_metadata: BTreeMap::new(),
            }),
            WriteCondition::MustNotExist,
        ));
    }

    for (_id, (rcp, orig_rev)) in pending_receipts {
        writes.push(PersistenceWrite::PutReceiptAndEvent(
            ReceiptAndEventInbox::Receipt(rcp),
            WriteCondition::ExactRevision(orig_rev),
        ));
    }

    if !writes.is_empty() {
        wctx.persistence.commit(writes).await?;
    }

    Ok(WebhookIngestResult {
        deduplicated: all_deduplicated,
        echo_suppressed: echo_suppressed_any,
        hint_reconciled: hint_only,
        delivery_id: primary_delivery_id.unwrap_or_else(|| {
            ubeeq_integration_contracts::DeliveryId::try_new(format!(
                "sha256:{}",
                sha256_hex(raw_bytes)
            ))
            .expect("deliv")
        }),
        received_at: now,
    })
}

/// Applies an incoming membership tier/cancellation change with monotonic `provider_revision`
/// ordering and selective reversal (revoking ONLY derived grants attributed to this source
/// when no manual override keeps them active, never touching pre-existing subscribers).
#[allow(clippy::too_many_arguments)]
pub async fn apply_membership_reversal(
    persistence: &dyn HostPersistencePort,
    clock: &dyn ClockPort,
    scope: &ScopeKey,
    source_campaign_id: &str,
    member_id: &str,
    test_mode: bool,
    incoming_provider_revision: u64,
    active: bool,
    tier_id: &str,
) -> Result<Vec<DerivedGrantRevocationRequest>, IntegrationError> {
    let now = clock.now_iso();
    let existing = persistence
        .get_membership_state(scope, source_campaign_id, member_id, test_mode)
        .await?;

    if let Some(prev) = &existing
        && incoming_provider_revision <= prev.last_provider_revision
    {
        // Out-of-order / replayed older membership event ignored
        return Ok(Vec::new());
    }

    let mut writes = Vec::new();
    let state_cond = match &existing {
        Some(prev) => WriteCondition::ExactRevision(prev.revision),
        None => WriteCondition::MustNotExist,
    };
    let next_state = MembershipStateRecord {
        scope: scope.clone(),
        campaign_id: source_campaign_id.to_string(),
        member_id: member_id.to_string(),
        test_mode,
        tier_id: tier_id.to_string(),
        active,
        effective_from: existing
            .as_ref()
            .map(|e| e.effective_from.clone())
            .unwrap_or_else(|| now.clone()),
        effective_until: if active { None } else { Some(now.clone()) },
        last_provider_revision: incoming_provider_revision,
        last_event_occurred_at: now.clone(),
        revision: existing.as_ref().map(|e| e.revision + 1).unwrap_or(1),
    };
    writes.push(PersistenceWrite::PutMembership(
        MembershipProjection::MembershipState(next_state),
        state_cond,
    ));

    let mut revocations = Vec::new();
    if !active {
        let grants = persistence
            .list_derived_grants_for_source(scope, source_campaign_id, member_id, test_mode)
            .await?;
        let mut deactivated_ids = BTreeSet::new();
        let mut deactivated_grants = Vec::new();
        for mut grant in grants {
            if !grant.active || grant.pre_existing_subscriber {
                continue;
            }
            if let Some(link) = persistence
                .get_membership_link(scope, &grant.mapping_id)
                .await?
                && link.revoked_at.is_none()
                && link
                    .manual_override
                    .as_ref()
                    .is_some_and(|ov| ov.grant_active)
            {
                continue;
            }
            let prev_rev = grant.revision;
            grant.active = false;
            grant.revoked_by_source_at = Some(now.clone());
            grant.revision += 1;
            deactivated_ids.insert(grant.grant_id.clone());
            deactivated_grants.push(grant.clone());
            writes.push(PersistenceWrite::PutMembership(
                MembershipProjection::DerivedGrant(grant),
                WriteCondition::ExactRevision(prev_rev),
            ));
        }

        let mut checked_targets = BTreeSet::new();
        let mut fenced_other_ids = BTreeSet::new();
        for grant in &deactivated_grants {
            let target_key = (
                grant.target_provider,
                grant.target_destination_id.clone(),
                grant.remote_subscriber_id.clone(),
            );
            if !checked_targets.insert(target_key) {
                continue;
            }

            let target_grants = persistence
                .list_derived_grants_for_target(
                    scope,
                    grant.target_provider,
                    &grant.target_destination_id,
                    &grant.remote_subscriber_id,
                    test_mode,
                )
                .await?;

            let mut still_granted = false;
            for mut other in target_grants {
                if deactivated_ids.contains(&other.grant_id) || !other.active {
                    continue;
                }
                let has_override = if let Some(link) = persistence
                    .get_membership_link(scope, &other.mapping_id)
                    .await?
                {
                    link.revoked_at.is_none()
                        && link
                            .manual_override
                            .as_ref()
                            .is_some_and(|ov| ov.grant_active)
                } else {
                    false
                };
                let source_campaign_active = persistence
                    .get_membership_state(
                        scope,
                        &other.source_campaign_id,
                        &other.source_member_id,
                        test_mode,
                    )
                    .await?
                    .is_none_or(|st| st.active);

                if other.pre_existing_subscriber || has_override || source_campaign_active {
                    still_granted = true;
                    // Fence surviving grant with ExactRevision so a concurrent reversal of the
                    // overlapping campaign cannot commit simultaneously and drop revocation.
                    if fenced_other_ids.insert(other.grant_id.clone()) {
                        let other_prev_rev = other.revision;
                        other.revision += 1;
                        writes.push(PersistenceWrite::PutMembership(
                            MembershipProjection::DerivedGrant(other),
                            WriteCondition::ExactRevision(other_prev_rev),
                        ));
                    }
                }
            }

            if !still_granted {
                revocations.push(DerivedGrantRevocationRequest {
                    destination_id: grant.target_destination_id.clone(),
                    remote_subscriber_id: grant.remote_subscriber_id.clone(),
                    source_campaign_id: source_campaign_id.to_string(),
                    source_member_id: member_id.to_string(),
                });
            }
        }
    }

    persistence.commit(writes).await?;
    Ok(revocations)
}

#[allow(dead_code)]
fn _unused_scope_type(_c: CellId) {}
