use crate::ports::{
    ActorContext, AuthoritySnapshot, ClockPort, HostAuthorityPort, HostPersistencePort,
    OutboundHttpPort, PersistenceWrite, SecurityAlertKind, TelemetryPort, TransitionTelemetryEvent,
    WorkAuthoritySnapshot, WriteCondition,
};
use crate::records::{
    ActivityEventRecord, ApplicationRecord, AttemptOutboxLease, BoundApprovalRecord,
    ConnectionGrantRecord, ConsentAttemptRecord, ConsentedIdentityLinkRecord, DerivedGrantRecord,
    IdempotencyRecord, IntegrationAccountSummary, IntegrationJobSummary, IntentAndApproval,
    InventoryItemRecord, InventorySnapshotRecord, InventorySourceMapping, JobFilter,
    MembershipProjection, MembershipStateRecord, OperationIntentRecord, OutboxEntry, Paged,
    PreviewRecord, ReceiptAndEventInbox, ReceiptRecord, RegistrationAuthorizationBinding, ScopeKey,
    SourceMappingRecord, WebhookInboxRecord,
};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use ubeeq_integration_contracts::{
    ActorId, ApplicationId, ApprovalId, AssetReference, AttemptId, BoxFuture, ConnectionId,
    CreatorId, DestinationId, IntegrationError, InventoryId, IsoTimestamp, JobId, OperationId,
    PreviewId, ProductCode, ProviderCapabilitySummary, ProviderHttpRequest, ProviderHttpResponse,
    ReceiptId, RequestId, TargetProviderSlug, TransportError, WorkId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    BeforeCommit,
    AfterCommitBeforeWakeup,
    AfterPersistIdempotencyKeyBeforeRemoteWrite,
    AfterRemoteWriteBeforeReceiptCommit,
}

pub type CrashHook = Box<dyn Fn(CrashPoint) -> Result<(), IntegrationError> + Send + Sync>;

#[derive(Default)]
struct StoreState {
    applications: BTreeMap<String, ApplicationRecord>,
    oauth_attempts: BTreeMap<String, ConsentAttemptRecord>,
    connections: BTreeMap<String, ConnectionGrantRecord>,
    inventories: BTreeMap<String, InventorySnapshotRecord>,
    inventory_items: BTreeMap<String, InventoryItemRecord>,
    source_mappings: BTreeMap<String, SourceMappingRecord>,
    previews: BTreeMap<String, PreviewRecord>,
    approvals: BTreeMap<String, BoundApprovalRecord>,
    operation_intents: BTreeMap<String, OperationIntentRecord>,
    jobs: BTreeMap<String, AttemptOutboxLease>,
    outbox: BTreeMap<String, OutboxEntry>,
    receipts: BTreeMap<String, ReceiptRecord>,
    webhook_inbox: BTreeMap<String, WebhookInboxRecord>,
    activity_events: BTreeMap<String, ActivityEventRecord>,
    membership_links: BTreeMap<String, ConsentedIdentityLinkRecord>,
    membership_states: BTreeMap<String, MembershipStateRecord>,
    derived_grants: BTreeMap<String, DerivedGrantRecord>,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    account_projections: BTreeMap<String, IntegrationAccountSummary>,
    job_projections: BTreeMap<String, IntegrationJobSummary>,
    armed_crash: Option<CrashPoint>,
}

/// Local transactional persistence store implementing `HostPersistencePort` with
/// atomic multi-record `commit`, optimistic revision/fence checks, and crash injection.
pub struct InMemoryPersistenceStore {
    state: Mutex<StoreState>,
}

pub type LocalRuntimeStore = InMemoryPersistenceStore;

impl Default for InMemoryPersistenceStore {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryPersistenceStore {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(StoreState::default()),
        }
    }

    pub fn arm_crash_once(&self, point: CrashPoint) {
        let mut guard = self.state.lock().expect("store lock");
        guard.armed_crash = Some(point);
    }

    pub fn check_and_consume_crash(&self, point: CrashPoint) -> Result<(), IntegrationError> {
        let mut guard = self.state.lock().expect("store lock");
        if guard.armed_crash == Some(point) {
            guard.armed_crash = None;
            return Err(IntegrationError::service_unavailable(
                "INJECTED_CRASH",
                format!("Simulated crash at {point:?}"),
                RequestId::try_new("req_crash").expect("literal"),
            ));
        }
        Ok(())
    }

    pub fn outbox_count(&self) -> usize {
        let guard = self.state.lock().expect("store lock");
        guard.outbox.len()
    }

    pub fn job_count(&self) -> usize {
        let guard = self.state.lock().expect("store lock");
        guard.jobs.len()
    }

    pub fn receipt_count(&self) -> usize {
        let guard = self.state.lock().expect("store lock");
        guard.receipts.len()
    }

    pub fn upsert_membership_state_raw(&self, rec: MembershipStateRecord) {
        let mut guard = self.state.lock().expect("store lock");
        let k =
            Self::membership_state_key(&rec.scope, &rec.campaign_id, &rec.member_id, rec.test_mode);
        guard.membership_states.insert(k, rec);
    }

    pub fn upsert_derived_grant_raw(&self, rec: DerivedGrantRecord) {
        let mut guard = self.state.lock().expect("store lock");
        let k = Self::derived_grant_key(&rec.scope, &rec.grant_id);
        guard.derived_grants.insert(k, rec);
    }

    fn scope_prefix(scope: &ScopeKey) -> String {
        format!(
            "{}|{}|{}",
            scope.product_code.as_str(),
            scope.tenant_id.as_str(),
            scope.cell_id.as_str()
        )
    }

    fn scoped_id(scope: &ScopeKey, id: &str) -> String {
        format!("{}|{id}", Self::scope_prefix(scope))
    }

    fn source_mapping_key(
        scope: &ScopeKey,
        creator_id: &CreatorId,
        provider: TargetProviderSlug,
        remote_owner: &str,
        object_kind: &str,
        remote_id: &str,
    ) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            Self::scope_prefix(scope),
            creator_id.as_str(),
            provider.as_str(),
            remote_owner,
            object_kind,
            remote_id
        )
    }

    fn inbox_key(
        scope: &ScopeKey,
        provider: TargetProviderSlug,
        installation_id: &str,
        test_mode: bool,
        delivery_key: &str,
    ) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            Self::scope_prefix(scope),
            provider.as_str(),
            installation_id,
            test_mode,
            delivery_key
        )
    }

    fn membership_state_key(
        scope: &ScopeKey,
        campaign_id: &str,
        member_id: &str,
        test_mode: bool,
    ) -> String {
        format!(
            "{}|{}|{}|{}",
            Self::scope_prefix(scope),
            campaign_id,
            member_id,
            test_mode
        )
    }

    fn derived_grant_key(scope: &ScopeKey, grant_id: &str) -> String {
        Self::scoped_id(scope, grant_id)
    }

    fn idempotency_key(
        scope: &ScopeKey,
        creator_id: &CreatorId,
        actor_id: &ActorId,
        route_key: &str,
        idem_key: &str,
    ) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            Self::scope_prefix(scope),
            creator_id.as_str(),
            actor_id.as_str(),
            route_key,
            idem_key
        )
    }

    fn check_rev_condition(
        existing_rev: Option<u64>,
        cond: &WriteCondition,
        label: &str,
        req_id: &RequestId,
    ) -> Result<(), IntegrationError> {
        match cond {
            WriteCondition::MustNotExist => {
                if existing_rev.is_some() {
                    return Err(IntegrationError::conflict(
                        "PRECONDITION_FAILED",
                        format!("{label} already exists"),
                        req_id.clone(),
                        None,
                    ));
                }
            }
            WriteCondition::ExactRevision(expected) => {
                if existing_rev != Some(*expected) {
                    return Err(IntegrationError::conflict(
                        "STALE_REVISION",
                        format!(
                            "{label} revision mismatch (expected {expected}, got {existing_rev:?})"
                        ),
                        req_id.clone(),
                        None,
                    ));
                }
            }
            WriteCondition::ActiveLease { .. } => {
                return Err(IntegrationError::conflict(
                    "INVALID_CONDITION",
                    format!("{label} does not support ActiveLease condition"),
                    req_id.clone(),
                    None,
                ));
            }
            WriteCondition::Unconditional => {}
        }
        Ok(())
    }

    fn check_job_condition(
        existing: Option<&AttemptOutboxLease>,
        cond: &WriteCondition,
        req_id: &RequestId,
    ) -> Result<(), IntegrationError> {
        match cond {
            WriteCondition::MustNotExist => {
                if existing.is_some() {
                    return Err(IntegrationError::conflict(
                        "PRECONDITION_FAILED",
                        "Job already exists",
                        req_id.clone(),
                        None,
                    ));
                }
            }
            WriteCondition::ExactRevision(expected) => {
                let actual = existing.map(|j| j.revision);
                if actual != Some(*expected) {
                    return Err(IntegrationError::conflict(
                        "STALE_REVISION",
                        format!("Job revision mismatch (expected {expected}, got {actual:?})"),
                        req_id.clone(),
                        None,
                    ));
                }
            }
            WriteCondition::ActiveLease {
                fence_token,
                lease_owner,
            } => {
                let Some(job) = existing else {
                    return Err(IntegrationError::conflict(
                        "STALE_LEASE",
                        "Job missing for active lease write",
                        req_id.clone(),
                        None,
                    ));
                };
                if job.fence_token != *fence_token
                    || job.lease_owner.as_deref() != Some(lease_owner.as_str())
                {
                    return Err(IntegrationError::conflict(
                        "STALE_LEASE",
                        format!(
                            "Lease fenced (expected token {fence_token} owner {lease_owner}, actual token {} owner {:?})",
                            job.fence_token, job.lease_owner
                        ),
                        req_id.clone(),
                        None,
                    ));
                }
            }
            WriteCondition::Unconditional => {}
        }
        Ok(())
    }

    fn paginate<T: Clone>(items: Vec<T>, cursor: Option<&str>, limit: u32) -> Paged<T> {
        let offset = cursor
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0)
            .min(items.len());
        let cap = (limit.clamp(1, 200)) as usize;
        let end = offset.saturating_add(cap).min(items.len());
        let next_cursor = if end < items.len() {
            Some(end.to_string())
        } else {
            None
        };
        Paged {
            items: items[offset..end].to_vec(),
            next_cursor,
        }
    }
}

impl HostPersistencePort for InMemoryPersistenceStore {
    fn commit<'a>(
        &'a self,
        writes: Vec<PersistenceWrite>,
    ) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_commit").expect("literal");
            let mut guard = self.state.lock().expect("store lock");
            if guard.armed_crash == Some(CrashPoint::BeforeCommit) {
                guard.armed_crash = None;
                return Err(IntegrationError::service_unavailable(
                    "INJECTED_CRASH",
                    "Simulated crash before durable commit",
                    req_id,
                ));
            }

            // Phase 1: Verify ALL conditions atomically before mutating anything
            for write in &writes {
                match write {
                    PersistenceWrite::PutRegistration(reg, cond) => match reg {
                        RegistrationAuthorizationBinding::Application(app) => {
                            let k = Self::scoped_id(&app.scope, app.id.as_str());
                            let rev = guard.applications.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "ApplicationRecord", &req_id)?;
                        }
                        RegistrationAuthorizationBinding::ConsentAttempt(att) => {
                            let k = Self::scoped_id(&att.scope, att.attempt_id.as_str());
                            let rev = guard.oauth_attempts.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "ConsentAttemptRecord", &req_id)?;
                        }
                        RegistrationAuthorizationBinding::ConnectionGrant(con) => {
                            let k = Self::scoped_id(&con.scope, con.id.as_str());
                            let rev = guard.connections.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "ConnectionGrantRecord", &req_id)?;
                        }
                    },
                    PersistenceWrite::PutInventory(inv, cond) => match inv {
                        InventorySourceMapping::Snapshot(snap) => {
                            let k = Self::scoped_id(&snap.scope, snap.id.as_str());
                            let rev = guard.inventories.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(
                                rev,
                                cond,
                                "InventorySnapshotRecord",
                                &req_id,
                            )?;
                        }
                        InventorySourceMapping::Item(item) => {
                            let k = Self::scoped_id(&item.scope, item.id.as_str());
                            let exists = guard.inventory_items.get(&k).map(|_| 1u64);
                            Self::check_rev_condition(
                                exists,
                                cond,
                                "InventoryItemRecord",
                                &req_id,
                            )?;
                        }
                        InventorySourceMapping::SourceMapping(map) => {
                            let k = Self::source_mapping_key(
                                &map.scope,
                                &map.creator_id,
                                map.provider,
                                &map.remote_owner,
                                &map.object_kind,
                                &map.remote_id,
                            );
                            let rev = guard.source_mappings.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "SourceMappingRecord", &req_id)?;
                        }
                    },
                    PersistenceWrite::PutIntentAndApproval(ia, cond) => match ia {
                        IntentAndApproval::Preview(p) => {
                            let k = Self::scoped_id(&p.scope, p.id.as_str());
                            let rev = guard.previews.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "PreviewRecord", &req_id)?;
                        }
                        IntentAndApproval::Approval(a) => {
                            let k = Self::scoped_id(&a.scope, a.id.as_str());
                            let rev = guard.approvals.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "BoundApprovalRecord", &req_id)?;
                        }
                        IntentAndApproval::OperationIntent(o) => {
                            let k = Self::scoped_id(&o.scope, o.id.as_str());
                            let rev = guard.operation_intents.get(&k).map(|r| r.revision);
                            Self::check_rev_condition(rev, cond, "OperationIntentRecord", &req_id)?;
                        }
                    },
                    PersistenceWrite::PutJobAndLease(job, cond) => {
                        let k = Self::scoped_id(&job.scope, job.job_id.as_str());
                        Self::check_job_condition(guard.jobs.get(&k), cond, &req_id)?;
                    }
                    PersistenceWrite::PutOutbox(entry, cond) => {
                        let k = Self::scoped_id(&entry.scope, &entry.outbox_id);
                        let rev = guard.outbox.get(&k).map(|r| r.revision);
                        Self::check_rev_condition(rev, cond, "OutboxEntry", &req_id)?;
                    }
                    PersistenceWrite::PutReceiptAndEvent(re, cond) => match re {
                        ReceiptAndEventInbox::Receipt(r) => {
                            let k = Self::scoped_id(&r.scope, r.id.as_str());
                            let rev = guard.receipts.get(&k).map(|x| x.revision);
                            Self::check_rev_condition(rev, cond, "ReceiptRecord", &req_id)?;
                        }
                        ReceiptAndEventInbox::WebhookInbox(w) => {
                            let k = Self::inbox_key(
                                &w.scope,
                                w.provider,
                                &w.installation_id,
                                w.test_mode,
                                &w.dedup_key,
                            );
                            let rev = guard.webhook_inbox.get(&k).map(|_| 1u64);
                            Self::check_rev_condition(rev, cond, "WebhookInboxRecord", &req_id)?;
                        }
                        ReceiptAndEventInbox::Activity(a) => {
                            let k = Self::scoped_id(&a.scope, a.id.as_str());
                            let rev = guard.activity_events.get(&k).map(|_| 1u64);
                            Self::check_rev_condition(rev, cond, "ActivityEventRecord", &req_id)?;
                        }
                    },
                    PersistenceWrite::PutMembership(m, cond) => match m {
                        MembershipProjection::IdentityLink(l) => {
                            let k = Self::scoped_id(&l.scope, &l.mapping_id);
                            let rev = guard.membership_links.get(&k).map(|x| x.revision);
                            Self::check_rev_condition(
                                rev,
                                cond,
                                "ConsentedIdentityLinkRecord",
                                &req_id,
                            )?;
                        }
                        MembershipProjection::MembershipState(s) => {
                            let k = Self::membership_state_key(
                                &s.scope,
                                &s.campaign_id,
                                &s.member_id,
                                s.test_mode,
                            );
                            let rev = guard.membership_states.get(&k).map(|x| x.revision);
                            Self::check_rev_condition(rev, cond, "MembershipStateRecord", &req_id)?;
                        }
                        MembershipProjection::DerivedGrant(g) => {
                            let k = Self::derived_grant_key(&g.scope, &g.grant_id);
                            let rev = guard.derived_grants.get(&k).map(|x| x.revision);
                            Self::check_rev_condition(rev, cond, "DerivedGrantRecord", &req_id)?;
                        }
                    },
                    PersistenceWrite::PutIdempotency(idem, cond) => {
                        let k = Self::idempotency_key(
                            &idem.scope,
                            &idem.creator_id,
                            &idem.actor_id,
                            &idem.route_key,
                            &idem.idempotency_key,
                        );
                        let rev = guard
                            .idempotency
                            .get(&k)
                            .filter(|prev| {
                                crate::worker::iso_gt(
                                    prev.expires_at.as_str(),
                                    idem.created_at.as_str(),
                                )
                            })
                            .map(|_| 1u64);
                        Self::check_rev_condition(rev, cond, "IdempotencyRecord", &req_id)?;
                    }
                    PersistenceWrite::PutAccountProjection(acc, cond) => {
                        let k = Self::scoped_id(&acc.scope, acc.id.as_str());
                        let rev = guard.account_projections.get(&k).map(|x| x.revision);
                        Self::check_rev_condition(rev, cond, "IntegrationAccountSummary", &req_id)?;
                    }
                    PersistenceWrite::PutJobProjection(job, cond) => {
                        let k = Self::scoped_id(&job.scope, job.id.as_str());
                        let rev = guard.job_projections.get(&k).map(|x| x.revision);
                        Self::check_rev_condition(rev, cond, "IntegrationJobSummary", &req_id)?;
                    }
                }
            }

            // Phase 2: Apply ALL writes
            for write in writes {
                match write {
                    PersistenceWrite::PutRegistration(reg, _) => match reg {
                        RegistrationAuthorizationBinding::Application(app) => {
                            let k = Self::scoped_id(&app.scope, app.id.as_str());
                            guard.applications.insert(k, app);
                        }
                        RegistrationAuthorizationBinding::ConsentAttempt(att) => {
                            let k = Self::scoped_id(&att.scope, att.attempt_id.as_str());
                            guard.oauth_attempts.insert(k, att);
                        }
                        RegistrationAuthorizationBinding::ConnectionGrant(con) => {
                            let k = Self::scoped_id(&con.scope, con.id.as_str());
                            guard.connections.insert(k, con);
                        }
                    },
                    PersistenceWrite::PutInventory(inv, _) => match inv {
                        InventorySourceMapping::Snapshot(snap) => {
                            let k = Self::scoped_id(&snap.scope, snap.id.as_str());
                            guard.inventories.insert(k, snap);
                        }
                        InventorySourceMapping::Item(item) => {
                            let k = Self::scoped_id(&item.scope, item.id.as_str());
                            guard.inventory_items.insert(k, item);
                        }
                        InventorySourceMapping::SourceMapping(map) => {
                            let k = Self::source_mapping_key(
                                &map.scope,
                                &map.creator_id,
                                map.provider,
                                &map.remote_owner,
                                &map.object_kind,
                                &map.remote_id,
                            );
                            guard.source_mappings.insert(k, map);
                        }
                    },
                    PersistenceWrite::PutIntentAndApproval(ia, _) => match ia {
                        IntentAndApproval::Preview(p) => {
                            let k = Self::scoped_id(&p.scope, p.id.as_str());
                            guard.previews.insert(k, p);
                        }
                        IntentAndApproval::Approval(a) => {
                            let k = Self::scoped_id(&a.scope, a.id.as_str());
                            guard.approvals.insert(k, a);
                        }
                        IntentAndApproval::OperationIntent(o) => {
                            let k = Self::scoped_id(&o.scope, o.id.as_str());
                            guard.operation_intents.insert(k, o);
                        }
                    },
                    PersistenceWrite::PutJobAndLease(job, _) => {
                        let k = Self::scoped_id(&job.scope, job.job_id.as_str());
                        guard.jobs.insert(k, job);
                    }
                    PersistenceWrite::PutOutbox(entry, _) => {
                        let k = Self::scoped_id(&entry.scope, &entry.outbox_id);
                        guard.outbox.insert(k, entry);
                    }
                    PersistenceWrite::PutReceiptAndEvent(re, _) => match re {
                        ReceiptAndEventInbox::Receipt(r) => {
                            let k = Self::scoped_id(&r.scope, r.id.as_str());
                            guard.receipts.insert(k, r);
                        }
                        ReceiptAndEventInbox::WebhookInbox(w) => {
                            let k = Self::inbox_key(
                                &w.scope,
                                w.provider,
                                &w.installation_id,
                                w.test_mode,
                                &w.dedup_key,
                            );
                            guard.webhook_inbox.insert(k, w);
                        }
                        ReceiptAndEventInbox::Activity(a) => {
                            let k = Self::scoped_id(&a.scope, a.id.as_str());
                            guard.activity_events.insert(k, a);
                        }
                    },
                    PersistenceWrite::PutMembership(m, _) => match m {
                        MembershipProjection::IdentityLink(l) => {
                            let k = Self::scoped_id(&l.scope, &l.mapping_id);
                            guard.membership_links.insert(k, l);
                        }
                        MembershipProjection::MembershipState(s) => {
                            let k = Self::membership_state_key(
                                &s.scope,
                                &s.campaign_id,
                                &s.member_id,
                                s.test_mode,
                            );
                            guard.membership_states.insert(k, s);
                        }
                        MembershipProjection::DerivedGrant(g) => {
                            let k = Self::derived_grant_key(&g.scope, &g.grant_id);
                            guard.derived_grants.insert(k, g);
                        }
                    },
                    PersistenceWrite::PutIdempotency(idem, _) => {
                        let k = Self::idempotency_key(
                            &idem.scope,
                            &idem.creator_id,
                            &idem.actor_id,
                            &idem.route_key,
                            &idem.idempotency_key,
                        );
                        guard.idempotency.insert(k, idem);
                    }
                    PersistenceWrite::PutAccountProjection(acc, _) => {
                        let k = Self::scoped_id(&acc.scope, acc.id.as_str());
                        guard.account_projections.insert(k, acc);
                    }
                    PersistenceWrite::PutJobProjection(job, _) => {
                        let k = Self::scoped_id(&job.scope, job.id.as_str());
                        guard.job_projections.insert(k, job);
                    }
                }
            }

            Ok(())
        })
    }

    fn get_application<'a>(
        &'a self,
        scope: &'a ScopeKey,
        app_id: &'a ApplicationId,
    ) -> BoxFuture<'a, Result<Option<ApplicationRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, app_id.as_str());
            Ok(guard
                .applications
                .get(&k)
                .filter(|a| a.scope == *scope && a.deleted_at.is_none())
                .cloned())
        })
    }

    fn list_applications<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ApplicationRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<ApplicationRecord> = guard
                .applications
                .values()
                .filter(|a| {
                    a.scope == *scope && a.creator_id == *creator_id && a.deleted_at.is_none()
                })
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn count_bound_connections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        app_id: &'a ApplicationId,
    ) -> BoxFuture<'a, Result<u64, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let count = guard
                .connections
                .values()
                .filter(|c| {
                    c.scope == *scope
                        && c.application_id.as_ref() == Some(app_id)
                        && c.disconnected_at.is_none()
                })
                .count() as u64;
            Ok(count)
        })
    }

    fn get_oauth_attempt<'a>(
        &'a self,
        scope: &'a ScopeKey,
        attempt_id: &'a AttemptId,
    ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, attempt_id.as_str());
            Ok(guard
                .oauth_attempts
                .get(&k)
                .filter(|a| a.scope == *scope)
                .cloned())
        })
    }

    fn get_oauth_attempt_by_state_hash<'a>(
        &'a self,
        provider: TargetProviderSlug,
        state_nonce_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .oauth_attempts
                .values()
                .find(|a| a.provider == provider && a.state_nonce_hash == state_nonce_hash)
                .cloned())
        })
    }

    fn get_connection<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
    ) -> BoxFuture<'a, Result<Option<ConnectionGrantRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, connection_id.as_str());
            Ok(guard
                .connections
                .get(&k)
                .filter(|c| c.scope == *scope)
                .cloned())
        })
    }

    fn list_connections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ConnectionGrantRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<ConnectionGrantRecord> = guard
                .connections
                .values()
                .filter(|c| {
                    c.scope == *scope
                        && c.has_active_creator(creator_id)
                        && provider.is_none_or(|p| c.provider == p)
                })
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn list_connections_by_installation<'a>(
        &'a self,
        provider: TargetProviderSlug,
        installation_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<ConnectionGrantRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .connections
                .values()
                .filter(|c| {
                    c.provider == provider
                        && c.installation_id.as_deref() == Some(installation_id)
                        && c.test_mode == test_mode
                        && c.disconnected_at.is_none()
                })
                .cloned()
                .collect())
        })
    }

    fn get_inventory<'a>(
        &'a self,
        scope: &'a ScopeKey,
        inventory_id: &'a InventoryId,
    ) -> BoxFuture<'a, Result<Option<InventorySnapshotRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, inventory_id.as_str());
            Ok(guard
                .inventories
                .get(&k)
                .filter(|i| i.scope == *scope)
                .cloned())
        })
    }

    fn list_inventories<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<InventorySnapshotRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<InventorySnapshotRecord> = guard
                .inventories
                .values()
                .filter(|i| i.scope == *scope && i.connection_id == *connection_id)
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn list_inventory_items<'a>(
        &'a self,
        scope: &'a ScopeKey,
        inventory_id: &'a InventoryId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<InventoryItemRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let mut items: Vec<InventoryItemRecord> = guard
                .inventory_items
                .values()
                .filter(|i| i.scope == *scope && i.inventory_id == *inventory_id)
                .cloned()
                .collect();
            items.sort_by_key(|i| i.position);
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn get_source_mapping_by_remote<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: TargetProviderSlug,
        remote_owner: &'a str,
        object_kind: &'a str,
        remote_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SourceMappingRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::source_mapping_key(
                scope,
                creator_id,
                provider,
                remote_owner,
                object_kind,
                remote_id,
            );
            Ok(guard.source_mappings.get(&k).cloned())
        })
    }

    fn get_preview<'a>(
        &'a self,
        scope: &'a ScopeKey,
        preview_id: &'a PreviewId,
    ) -> BoxFuture<'a, Result<Option<PreviewRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, preview_id.as_str());
            Ok(guard
                .previews
                .get(&k)
                .filter(|p| p.scope == *scope)
                .cloned())
        })
    }

    fn get_approval<'a>(
        &'a self,
        scope: &'a ScopeKey,
        approval_id: &'a ApprovalId,
    ) -> BoxFuture<'a, Result<Option<BoundApprovalRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, approval_id.as_str());
            Ok(guard
                .approvals
                .get(&k)
                .filter(|a| a.scope == *scope)
                .cloned())
        })
    }

    fn get_operation_intent<'a>(
        &'a self,
        scope: &'a ScopeKey,
        operation_id: &'a OperationId,
    ) -> BoxFuture<'a, Result<Option<OperationIntentRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, operation_id.as_str());
            Ok(guard
                .operation_intents
                .get(&k)
                .filter(|o| o.scope == *scope)
                .cloned())
        })
    }

    fn list_operation_intents<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<OperationIntentRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<OperationIntentRecord> = guard
                .operation_intents
                .values()
                .filter(|o| {
                    o.scope == *scope
                        && o.creator_id == *creator_id
                        && provider.is_none_or(|p| o.provider == p)
                })
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn get_job<'a>(
        &'a self,
        scope: &'a ScopeKey,
        job_id: &'a JobId,
    ) -> BoxFuture<'a, Result<Option<AttemptOutboxLease>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, job_id.as_str());
            Ok(guard.jobs.get(&k).filter(|j| j.scope == *scope).cloned())
        })
    }

    fn list_jobs<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        filter: JobFilter,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<AttemptOutboxLease>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<AttemptOutboxLease> = guard
                .jobs
                .values()
                .filter(|j| {
                    j.scope == *scope
                        && j.creator_id == *creator_id
                        && filter.provider.is_none_or(|p| j.provider == p)
                        && filter.state.is_none_or(|s| j.state == s)
                        && filter
                            .work_id
                            .as_ref()
                            .is_none_or(|w| j.work_id.as_ref() == Some(w))
                })
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn list_due_jobs<'a>(
        &'a self,
        scope: &'a ScopeKey,
        now_iso: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<AttemptOutboxLease>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let cap = limit.clamp(1, 200) as usize;
            let items: Vec<AttemptOutboxLease> = guard
                .jobs
                .values()
                .filter(|j| {
                    j.scope == *scope
                        && ((matches!(
                            j.state,
                            ubeeq_integration_contracts::JobState::Scheduled
                                | ubeeq_integration_contracts::JobState::Queued
                                | ubeeq_integration_contracts::JobState::RetryWait
                                | ubeeq_integration_contracts::JobState::Verifying
                        ) && crate::worker::iso_le_due(j.next_due_at.as_str(), now_iso))
                            || (j.state == ubeeq_integration_contracts::JobState::Uncertain
                                && matches!(
                                    j.last_outcome,
                                    Some(
                                        ubeeq_integration_contracts::StepOutcomeKind::ContinueWithCheckpoint
                                            | ubeeq_integration_contracts::StepOutcomeKind::RetryAfter
                                    )
                                )
                                && crate::worker::iso_le_due(j.next_due_at.as_str(), now_iso))
                            || (j.state == ubeeq_integration_contracts::JobState::CancelRequested
                                && j.lease_expires_at.as_ref().is_none_or(|exp| {
                                    crate::worker::iso_le_expiry(exp.as_str(), now_iso)
                                })))
                })
                .take(cap)
                .cloned()
                .collect();
            Ok(items)
        })
    }

    fn list_unpublished_outbox<'a>(
        &'a self,
        scope: &'a ScopeKey,
        older_than_iso: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<OutboxEntry>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let cap = limit.clamp(1, 200) as usize;
            let items: Vec<OutboxEntry> = guard
                .outbox
                .values()
                .filter(|o| {
                    o.scope == *scope
                        && o.published_at.is_none()
                        && crate::worker::iso_le_due(o.available_at.as_str(), older_than_iso)
                })
                .take(cap)
                .cloned()
                .collect();
            Ok(items)
        })
    }

    fn get_receipt<'a>(
        &'a self,
        scope: &'a ScopeKey,
        receipt_id: &'a ReceiptId,
    ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, receipt_id.as_str());
            Ok(guard
                .receipts
                .get(&k)
                .filter(|r| r.scope == *scope)
                .cloned())
        })
    }

    fn get_receipt_by_remote<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
        remote_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .receipts
                .values()
                .find(|r| r.scope == *scope && r.provider == provider && r.remote_id == remote_id)
                .cloned())
        })
    }

    fn get_inbox_event<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
        installation_id: &'a str,
        test_mode: bool,
        delivery_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<WebhookInboxRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::inbox_key(scope, provider, installation_id, test_mode, delivery_key);
            Ok(guard.webhook_inbox.get(&k).cloned())
        })
    }

    fn list_connection_activity<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ActivityEventRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let items: Vec<ActivityEventRecord> = guard
                .activity_events
                .values()
                .filter(|a| a.scope == *scope && a.connection_id == *connection_id)
                .cloned()
                .collect();
            Ok(Self::paginate(items, cursor, limit))
        })
    }

    fn get_membership_link<'a>(
        &'a self,
        scope: &'a ScopeKey,
        mapping_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ConsentedIdentityLinkRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::scoped_id(scope, mapping_id);
            Ok(guard
                .membership_links
                .get(&k)
                .filter(|m| m.scope == *scope)
                .cloned())
        })
    }

    fn get_membership_state<'a>(
        &'a self,
        scope: &'a ScopeKey,
        campaign_id: &'a str,
        member_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Option<MembershipStateRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::membership_state_key(scope, campaign_id, member_id, test_mode);
            Ok(guard.membership_states.get(&k).cloned())
        })
    }

    fn list_derived_grants_for_source<'a>(
        &'a self,
        scope: &'a ScopeKey,
        source_campaign_id: &'a str,
        member_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .derived_grants
                .values()
                .filter(|g| {
                    g.scope == *scope
                        && g.source_campaign_id == source_campaign_id
                        && g.source_member_id == member_id
                        && g.test_mode == test_mode
                })
                .cloned()
                .collect())
        })
    }

    fn list_derived_grants_for_target<'a>(
        &'a self,
        scope: &'a ScopeKey,
        target_provider: TargetProviderSlug,
        target_destination_id: &'a DestinationId,
        remote_subscriber_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .derived_grants
                .values()
                .filter(|g| {
                    g.scope == *scope
                        && g.target_provider == target_provider
                        && g.target_destination_id == *target_destination_id
                        && g.remote_subscriber_id == remote_subscriber_id
                        && g.test_mode == test_mode
                })
                .cloned()
                .collect())
        })
    }

    fn get_idempotency<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        actor_id: &'a ActorId,
        route_key: &'a str,
        idempotency_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<IdempotencyRecord>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            let k = Self::idempotency_key(scope, creator_id, actor_id, route_key, idempotency_key);
            Ok(guard.idempotency.get(&k).cloned())
        })
    }

    fn list_account_projections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
    ) -> BoxFuture<'a, Result<Vec<IntegrationAccountSummary>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .account_projections
                .values()
                .filter(|a| a.scope == *scope && a.creator_id == *creator_id)
                .cloned()
                .collect())
        })
    }

    fn list_job_projections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        integration_account_id: &'a ConnectionId,
    ) -> BoxFuture<'a, Result<Vec<IntegrationJobSummary>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().expect("store lock");
            Ok(guard
                .job_projections
                .values()
                .filter(|j| {
                    j.scope == *scope && j.integration_account_id == *integration_account_id
                })
                .cloned()
                .collect())
        })
    }
}

/// Wall-clock implementation of `ClockPort` backed by `std::time::SystemTime` and `uuid::Uuid::new_v4`.
pub struct SystemClock;

impl ClockPort for SystemClock {
    fn now_unix_millis(&self) -> i64 {
        let dur = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        dur.as_millis() as i64
    }

    fn now_iso(&self) -> IsoTimestamp {
        let dt =
            OffsetDateTime::from_unix_timestamp_nanos((self.now_unix_millis() as i128) * 1_000_000)
                .unwrap_or(OffsetDateTime::UNIX_EPOCH);
        let s = dt.format(&Rfc3339).expect("rfc3339");
        IsoTimestamp::try_new(s).expect("iso")
    }

    fn new_uuid_v4(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}

/// Deterministic test clock implementing `ClockPort`.
pub struct DeterministicClock {
    millis: AtomicI64,
    uuid_seq: AtomicU64,
}

impl DeterministicClock {
    pub fn new(start_unix_millis: i64) -> Self {
        Self {
            millis: AtomicI64::new(start_unix_millis),
            uuid_seq: AtomicU64::new(0),
        }
    }

    pub fn from_rfc3339(ts: &str) -> Self {
        let dt = OffsetDateTime::parse(ts, &Rfc3339).expect("valid RFC3339 timestamp");
        let millis = (dt.unix_timestamp_nanos() / 1_000_000) as i64;
        Self::new(millis)
    }

    pub fn advance_seconds(&self, secs: i64) {
        self.millis.fetch_add(secs * 1000, Ordering::SeqCst);
    }

    pub fn format_offset_seconds(&self, offset_secs: i64) -> IsoTimestamp {
        let target_ms = self.now_unix_millis() + offset_secs * 1000;
        let dt = OffsetDateTime::from_unix_timestamp_nanos((target_ms as i128) * 1_000_000)
            .expect("valid timestamp");
        let s = dt.format(&Rfc3339).expect("rfc3339 format");
        IsoTimestamp::try_new(s).expect("iso timestamp")
    }
}

impl ClockPort for DeterministicClock {
    fn now_unix_millis(&self) -> i64 {
        self.millis.load(Ordering::SeqCst)
    }

    fn now_iso(&self) -> IsoTimestamp {
        self.format_offset_seconds(0)
    }

    fn new_uuid_v4(&self) -> String {
        let seq = self.uuid_seq.fetch_add(1, Ordering::SeqCst) + 1;
        format!("00000000-0000-4000-8000-{seq:012x}")
    }
}

#[derive(Default)]
struct TelemetryState {
    pub transitions: Vec<TransitionTelemetryEvent>,
    pub metrics: Vec<(String, f64)>,
    pub alerts: Vec<(SecurityAlertKind, ScopeKey, String)>,
    pub wakeups: Vec<(ScopeKey, JobId, u32)>,
}

pub struct InMemoryTelemetry {
    state: Mutex<TelemetryState>,
}

impl Default for InMemoryTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryTelemetry {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(TelemetryState::default()),
        }
    }

    pub fn wakeups(&self) -> Vec<(ScopeKey, JobId, u32)> {
        self.state.lock().expect("tel lock").wakeups.clone()
    }

    pub fn alerts(&self) -> Vec<(SecurityAlertKind, ScopeKey, String)> {
        self.state.lock().expect("tel lock").alerts.clone()
    }

    pub fn transitions(&self) -> Vec<TransitionTelemetryEvent> {
        self.state.lock().expect("tel lock").transitions.clone()
    }
}

impl TelemetryPort for InMemoryTelemetry {
    fn record_transition(&self, event: TransitionTelemetryEvent) {
        self.state.lock().expect("tel lock").transitions.push(event);
    }

    fn record_metric(&self, name: &'static str, value: f64, _labels: &[(&'static str, &str)]) {
        self.state
            .lock()
            .expect("tel lock")
            .metrics
            .push((name.to_string(), value));
    }

    fn emit_security_alert(&self, kind: SecurityAlertKind, scope: &ScopeKey, detail: &str) {
        self.state
            .lock()
            .expect("tel lock")
            .alerts
            .push((kind, scope.clone(), detail.to_string()));
    }

    fn notify_queue_wakeup<'a>(
        &'a self,
        scope: &'a ScopeKey,
        job_id: &'a JobId,
        schema_version: u32,
    ) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            self.state.lock().expect("tel lock").wakeups.push((
                scope.clone(),
                job_id.clone(),
                schema_version,
            ));
            Ok(())
        })
    }
}

#[derive(Default)]
struct AuthorityState {
    actors: BTreeMap<(ProductCode, String, String, TargetProviderSlug), AuthoritySnapshot>,
    capabilities: BTreeMap<ProductCode, Vec<ProviderCapabilitySummary>>,
    works: BTreeMap<String, WorkAuthoritySnapshot>,
    shared_admin_denied: BTreeMap<String, bool>,
}

/// Configurable in-memory `HostAuthorityPort` for testing isolation, revocation, and policy gates.
pub struct InMemoryAuthority {
    state: RwLock<AuthorityState>,
}

impl Default for InMemoryAuthority {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryAuthority {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(AuthorityState::default()),
        }
    }

    pub fn set_actor_authority(
        &self,
        product: ProductCode,
        tenant_id: &str,
        actor_id: &str,
        provider: TargetProviderSlug,
        snapshot: AuthoritySnapshot,
    ) {
        let mut guard = self.state.write().expect("auth lock");
        guard.actors.insert(
            (
                product,
                tenant_id.to_string(),
                actor_id.to_string(),
                provider,
            ),
            snapshot,
        );
    }

    pub fn set_capabilities(&self, product: ProductCode, caps: Vec<ProviderCapabilitySummary>) {
        let mut guard = self.state.write().expect("auth lock");
        guard.capabilities.insert(product, caps);
    }

    pub fn set_work_authority(
        &self,
        scope: &ScopeKey,
        work_id: &WorkId,
        snapshot: WorkAuthoritySnapshot,
    ) {
        let mut guard = self.state.write().expect("auth lock");
        let k = format!(
            "{}|{}|{}|{}",
            scope.product_code.as_str(),
            scope.tenant_id.as_str(),
            scope.cell_id.as_str(),
            work_id.as_str()
        );
        guard.works.insert(k, snapshot);
    }

    pub fn set_shared_admin_denied(&self, actor_id: &str, creator_id: &str, denied: bool) {
        let mut guard = self.state.write().expect("auth lock");
        guard
            .shared_admin_denied
            .insert(format!("{actor_id}|{creator_id}"), denied);
    }
}

impl HostAuthorityPort for InMemoryAuthority {
    fn check_actor_authority<'a>(
        &'a self,
        ctx: &'a ActorContext,
        provider: TargetProviderSlug,
    ) -> BoxFuture<'a, Result<AuthoritySnapshot, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.read().expect("auth lock");
            guard
                .actors
                .get(&(
                    ctx.scope.product_code,
                    ctx.scope.tenant_id.as_str().to_string(),
                    ctx.actor_id.as_str().to_string(),
                    provider,
                ))
                .cloned()
                .ok_or_else(|| {
                    IntegrationError::forbidden(
                        "AUTHORITY_DENIED",
                        "Actor has no authority grant in this tenant/product",
                        ctx.request_id.clone(),
                    )
                })
        })
    }

    fn list_provider_capabilities<'a>(
        &'a self,
        ctx: &'a ActorContext,
    ) -> BoxFuture<'a, Result<Vec<ProviderCapabilitySummary>, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.read().expect("auth lock");
            Ok(guard
                .capabilities
                .get(&ctx.scope.product_code)
                .cloned()
                .unwrap_or_default())
        })
    }

    fn check_work_authority<'a>(
        &'a self,
        scope: &'a ScopeKey,
        _creator_id: &'a CreatorId,
        work_id: &'a WorkId,
        _work_revision: &'a str,
        _asset_refs: &'a [AssetReference],
    ) -> BoxFuture<'a, Result<WorkAuthoritySnapshot, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.read().expect("auth lock");
            let k = format!(
                "{}|{}|{}|{}",
                scope.product_code.as_str(),
                scope.tenant_id.as_str(),
                scope.cell_id.as_str(),
                work_id.as_str()
            );
            guard.works.get(&k).cloned().ok_or_else(|| {
                IntegrationError::not_found(
                    "WORK_NOT_FOUND",
                    "Work not found in scope",
                    RequestId::try_new("req_work").expect("literal"),
                )
            })
        })
    }

    fn check_shared_admin_authority<'a>(
        &'a self,
        _scope: &'a ScopeKey,
        actor_id: &'a ActorId,
        affected_creator_ids: &'a [CreatorId],
    ) -> BoxFuture<'a, Result<bool, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.read().expect("auth lock");
            for creator in affected_creator_ids {
                let k = format!("{}|{}", actor_id.as_str(), creator.as_str());
                if guard.shared_admin_denied.get(&k).copied().unwrap_or(false) {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }
}

#[derive(Default)]
pub struct MockOutboundHttpPort {
    responses: Mutex<VecDeque<Result<ProviderHttpResponse, TransportError>>>,
    captured: Mutex<Vec<ProviderHttpRequest>>,
}

impl MockOutboundHttpPort {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_response(&self, resp: Result<ProviderHttpResponse, TransportError>) {
        self.responses.lock().expect("http lock").push_back(resp);
    }

    pub fn captured_requests(&self) -> Vec<ProviderHttpRequest> {
        self.captured.lock().expect("http lock").clone()
    }
}

impl OutboundHttpPort for MockOutboundHttpPort {
    fn send<'a>(
        &'a self,
        request: ProviderHttpRequest,
    ) -> BoxFuture<'a, Result<ProviderHttpResponse, TransportError>> {
        Box::pin(async move {
            self.captured.lock().expect("http lock").push(request);
            self.responses
                .lock()
                .expect("http lock")
                .pop_front()
                .unwrap_or_else(|| {
                    Err(TransportError::Network {
                        message: "No mock HTTP response queued".to_string(),
                        retryable: true,
                    })
                })
        })
    }
}
