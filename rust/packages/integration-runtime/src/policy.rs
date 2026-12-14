use crate::ports::{AuthoritySnapshot, WorkAuthoritySnapshot};
use crate::records::{BoundApprovalRecord, ConnectionGrantRecord, ConsentAttemptRecord, ScopeKey};
use ubeeq_integration_contracts::{
    ApplicationId, CreatorId, DestinationId, DestinationSummary, EstablishedGrant,
    IntegrationError, OperationIntent, ProductCode, ProviderCapabilitySummary, RegistrationMode,
    RequestId, TaggedOperationName, TaggedOperationRequest, VisibilityLevel,
};

/// Pillar 1: Managed vs Own-App entitlement and admin gating.
pub fn evaluate_registration_policy(
    scope: &ScopeKey,
    authority: &AuthoritySnapshot,
    capability: &ProviderCapabilitySummary,
    mode: RegistrationMode,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if !authority.creator_active || !authority.actor_allowed_manage {
        return Err(IntegrationError::forbidden(
            "AUTHORITY_REVOKED",
            "Actor or creator lacks active management authority",
            request_id.clone(),
        ));
    }
    if !authority.active_holds.is_empty() {
        return Err(IntegrationError::forbidden(
            "INTEGRATION_HOLD_ACTIVE",
            format!(
                "Active integration hold: {}",
                authority.active_holds.join(",")
            ),
            request_id.clone(),
        ));
    }
    if !authority.regional_policy_ok {
        return Err(IntegrationError::forbidden(
            "REGIONAL_POLICY_BLOCKED",
            "Regional policy blocks this integration action",
            request_id.clone(),
        ));
    }
    if !capability.registration_modes.contains(&mode) {
        return Err(IntegrationError::unprocessable_entity(
            "UNSUPPORTED_REGISTRATION_MODE",
            format!(
                "Registration mode {:?} is not enabled for {}",
                mode, capability.provider
            ),
            request_id.clone(),
        ));
    }

    if mode != RegistrationMode::ManagedUbeeqApp {
        let bypass_plan = scope.product_code == ProductCode::Ub && authority.billing_independent;
        if !bypass_plan
            && capability.plan_eligibility.requires_paid_plan_for_own_app
            && !authority.own_app_entitled
        {
            return Err(IntegrationError::forbidden(
                "PLAN_REQUIRED",
                "Own-app registration mode requires an eligible plan",
                request_id.clone(),
            ));
        }
    }

    Ok(())
}

/// Pillar 2: Single-use expiring consent binding, disconnection fence & identity pinning.
pub fn verify_consent_callback_binding(
    attempt: &ConsentAttemptRecord,
    existing_connection: Option<&ConnectionGrantRecord>,
    established: &EstablishedGrant,
    now_iso: &str,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if attempt.consumed_at.is_some() {
        return Err(IntegrationError::conflict(
            "OAUTH_STATE_ALREADY_USED",
            "Authorization state has already been consumed",
            request_id.clone(),
            Some("restart_connect".to_string()),
        ));
    }
    if crate::worker::iso_le_expiry(attempt.expires_at.as_str(), now_iso) {
        return Err(IntegrationError::conflict(
            "OAUTH_STATE_EXPIRED",
            "Authorization challenge has expired",
            request_id.clone(),
            Some("restart_connect".to_string()),
        ));
    }
    if established.issuer != attempt.issuer {
        return Err(IntegrationError::conflict(
            "ISSUER_MISMATCH",
            "Callback issuer does not match consent attempt",
            request_id.clone(),
            None,
        ));
    }

    if let Some(existing) = existing_connection {
        if existing.disconnected_at.is_some()
            || existing.revocation_generation > attempt.min_revocation_generation
        {
            return Err(IntegrationError::conflict(
                "CONNECTION_DISCONNECTED",
                "Cannot resurrect a disconnected connection with a prior consent attempt",
                request_id.clone(),
                Some("create_connection".to_string()),
            ));
        }
        if existing.remote_subject_id != established.remote_subject_id {
            return Err(IntegrationError::conflict(
                "IDENTITY_MISMATCH",
                "Remote account identity changed; automatic rebinding is forbidden",
                request_id.clone(),
                Some("create_new_connection".to_string()),
            ));
        }
    }

    for required in &attempt.requested_scopes {
        if !established.granted_scopes.iter().any(|s| s == required) {
            return Err(IntegrationError::forbidden(
                "MISSING_GRANTED_SCOPES",
                format!("Remote grant omitted required scope '{required}'"),
                request_id.clone(),
            ));
        }
    }

    Ok(())
}

/// Pillar 4: Cross-creator sharing & independent detach.
pub fn evaluate_shared_connection_change(
    connection_scope: &ScopeKey,
    target_scope: &ScopeKey,
    target_creators: &[CreatorId],
    all_shared_admin_ok: bool,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if connection_scope != target_scope {
        return Err(IntegrationError::forbidden(
            "CROSS_TENANT_SHARING_FORBIDDEN",
            "Shared grants cannot cross product, tenant, or cell boundaries",
            request_id.clone(),
        ));
    }
    if target_creators.is_empty() {
        return Err(IntegrationError::bad_request(
            "INVALID_INPUT",
            "At least one creator binding is required",
            request_id.clone(),
        ));
    }
    if !all_shared_admin_ok {
        return Err(IntegrationError::forbidden(
            "SHARED_ADMIN_AUTHORITY_REQUIRED",
            "Actor lacks administration authority across all affected shared creators",
            request_id.clone(),
        ));
    }
    Ok(())
}

/// Pillar 5 & 6: Execution-time authority recheck across actor, connection, capability,
/// explicit R5 fields, destination audience, and product-specific gates.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_execution_authority(
    scope: &ScopeKey,
    authority: &AuthoritySnapshot,
    capability: &ProviderCapabilitySummary,
    connection: &ConnectionGrantRecord,
    destination: Option<&DestinationSummary>,
    op: &TaggedOperationRequest,
    required_scopes: &[String],
    work: Option<&WorkAuthoritySnapshot>,
    approval: Option<&BoundApprovalRecord>,
    preview_digest: Option<&str>,
    is_operator: bool,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if !authority.creator_active || !authority.actor_allowed_manage {
        return Err(IntegrationError::forbidden(
            "AUTHORITY_REVOKED",
            "Creator or actor authority is no longer active",
            request_id.clone(),
        ));
    }
    if !authority.active_holds.is_empty() {
        return Err(IntegrationError::forbidden(
            "INTEGRATION_HOLD_ACTIVE",
            "Account has an active moderation or integration hold",
            request_id.clone(),
        ));
    }
    if !authority.monthly_budget_ok || !authority.regional_policy_ok {
        return Err(IntegrationError::forbidden(
            "POLICY_BLOCKED",
            "Budget or regional policy blocks execution",
            request_id.clone(),
        ));
    }
    if matches!(authority.quota_remaining, Some(0)) {
        return Err(IntegrationError::too_many_requests(
            "QUOTA_EXHAUSTED",
            "Integration quota exhausted",
            request_id.clone(),
        ));
    }

    if connection.scope != *scope {
        return Err(IntegrationError::forbidden(
            "CROSS_TENANT_ACCESS_FORBIDDEN",
            "Connection belongs to another scope",
            request_id.clone(),
        ));
    }
    if connection.disconnected_at.is_some() {
        return Err(IntegrationError::conflict(
            "CONNECTION_DISCONNECTED",
            "Connection has been disconnected",
            request_id.clone(),
            Some("reconnect".to_string()),
        ));
    }
    for req_scope in required_scopes {
        if !connection.granted_scopes.iter().any(|g| g == req_scope) {
            return Err(IntegrationError::forbidden(
                "MISSING_GRANTED_SCOPES",
                format!("Connection is missing required scope '{req_scope}'"),
                request_id.clone(),
            ));
        }
    }

    let op_name = op.operation_name().as_str();
    let op_cap = capability
        .operations
        .iter()
        .find(|c| c.operation.as_str() == op_name)
        .ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                format!(
                    "Operation '{op_name}' is not declared for {}",
                    op.provider()
                ),
                request_id.clone(),
            )
        })?;
    if !op_cap.enabled || (!is_operator && !op_cap.customer_enabled) {
        return Err(IntegrationError::forbidden(
            "FEATURE_DISABLED",
            format!("Operation '{op_name}' is disabled by capability manifest"),
            request_id.clone(),
        ));
    }

    if connection.registration_mode != RegistrationMode::ManagedUbeeqApp {
        let bypass_plan = scope.product_code == ProductCode::Ub && authority.billing_independent;
        if !bypass_plan
            && capability.plan_eligibility.requires_paid_plan_for_own_app
            && !authority.own_app_entitled
        {
            return Err(IntegrationError::forbidden(
                "PLAN_REQUIRED",
                "Plan entitlement revoked for own-app operation",
                request_id.clone(),
            ));
        }
    }

    if !op.explicit_confirmation_ok() {
        return Err(IntegrationError::unprocessable_entity(
            "MISSING_DECLARATION",
            "Explicit operation confirmation flags must be true",
            request_id.clone(),
        ));
    }

    if let Some(vis) = op.explicit_visibility() {
        if !capability.audiences.contains(&vis) {
            return Err(IntegrationError::unprocessable_entity(
                "UNSUPPORTED_AUDIENCE",
                format!("Requested visibility {:?} is not supported", vis),
                request_id.clone(),
            ));
        }
        if let Some(dest) = destination {
            if !dest.audiences.contains(&vis) {
                return Err(IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_AUDIENCE",
                    format!(
                        "Destination '{}' does not support visibility {:?}; refusing to widen audience",
                        dest.id, vis
                    ),
                    request_id.clone(),
                ));
            }
            if !dest.supported_operations.is_empty()
                && !dest.supported_operations.iter().any(|s| s == op_name)
            {
                return Err(IntegrationError::unprocessable_entity(
                    "UNSUPPORTED_OPERATION",
                    format!("Destination '{}' does not support '{op_name}'", dest.id),
                    request_id.clone(),
                ));
            }
        }
    }

    if scope.product_code == ProductCode::Nf {
        if capability.feature_gates.discovery || capability.feature_gates.challenges {
            return Err(IntegrationError::forbidden(
                "FEATURE_DISABLED",
                "Discovery and challenge surfaces are disabled for this product",
                request_id.clone(),
            ));
        }
        if let Some(w) = work {
            let vis = op.explicit_visibility().unwrap_or(VisibilityLevel::Private);
            evaluate_nf_adult_assurance_policy(w, capability, vis, request_id)?;
        }
    }

    if scope.product_code == ProductCode::Bp
        && let Some(w) = work
    {
        let digest = preview_digest.unwrap_or("");
        let vis = op.explicit_visibility().unwrap_or(VisibilityLevel::Private);
        evaluate_bp_brand_safety_policy(
            w,
            approval,
            digest,
            connection.application_id.as_ref(),
            op.destination_id(),
            vis,
            request_id,
        )?;
    }

    // Also enforce destination-level org approval if declared on destination even outside BP
    if let Some(dest) = destination
        && dest.requires_org_approval
        && approval.is_none()
        && scope.product_code != ProductCode::Bp
    {
        return Err(IntegrationError::forbidden(
            "APPROVAL_REQUIRED",
            "Destination requires explicit approval record",
            request_id.clone(),
        ));
    }

    // Organization publish strictly requires organizationId match when work has one
    if op.operation_name() == TaggedOperationName::OrganizationPublish
        && let (Some(op_org), Some(w)) = (op.organization_id(), work)
        && w.organization_id.as_ref() != Some(op_org)
    {
        return Err(IntegrationError::forbidden(
            "ORGANIZATION_MISMATCH",
            "Work organization does not match organization_publish target",
            request_id.clone(),
        ));
    }

    Ok(())
}

/// Product B (`ProductCode::Nf`) 5-stage fail-closed adult assurance & no-discovery gate.
pub fn evaluate_nf_adult_assurance_policy(
    work: &WorkAuthoritySnapshot,
    capability: &ProviderCapabilitySummary,
    _audience: VisibilityLevel,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if capability.feature_gates.discovery || capability.feature_gates.challenges {
        return Err(IntegrationError::forbidden(
            "FEATURE_DISABLED",
            "Discovery and challenges are prohibited",
            request_id.clone(),
        ));
    }
    if !work.rights_attested || !work.consent_attested {
        return Err(IntegrationError::forbidden(
            "RIGHTS_OR_CONSENT_MISSING",
            "Work rights and consent attestations are required",
            request_id.clone(),
        ));
    }
    if work.violence_or_exploitation_signal {
        return Err(IntegrationError::forbidden(
            "VIOLENCE_OR_EXPLOITATION_BLOCKED",
            "Content blocked by safety policy",
            request_id.clone(),
        ));
    }
    if work.nudity_signal.as_deref() == Some("explicit_sexual") {
        return Err(IntegrationError::forbidden(
            "EXPLICIT_SEXUAL_CONTENT_PROHIBITED",
            "Explicit sexual content is prohibited",
            request_id.clone(),
        ));
    }
    if work.adult_subject_assurance_confirmed != Some(true) || !work.adult_attested {
        return Err(IntegrationError::forbidden(
            "ADULT_SUBJECT_ASSURANCE_MISSING",
            "18+ adult subject assurance confirmation is required",
            request_id.clone(),
        ));
    }
    match work.detected_min_age_estimate {
        Some(age) if age.is_finite() && age >= 18.0 => {}
        _ => {
            return Err(IntegrationError::forbidden(
                "AGE_ASSURANCE_HOLD",
                "Detected minimum age estimate must be >= 18.0",
                request_id.clone(),
            ));
        }
    }
    match work.age_detection_confidence {
        Some(conf) if conf.is_finite() && conf >= 0.90 => {}
        _ => {
            return Err(IntegrationError::forbidden(
                "AGE_ASSURANCE_HOLD",
                "Age detection confidence must be >= 0.90",
                request_id.clone(),
            ));
        }
    }
    Ok(())
}

/// Product C (`ProductCode::Bp`) 5-stage brand-safety & bound organization approval gate.
pub fn evaluate_bp_brand_safety_policy(
    work: &WorkAuthoritySnapshot,
    approval: Option<&BoundApprovalRecord>,
    preview_digest: &str,
    application_id: Option<&ApplicationId>,
    destination_id: &DestinationId,
    audience: VisibilityLevel,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if work.violence_or_exploitation_signal
        || work.nudity_signal.as_deref() == Some("explicit_sexual")
        || work
            .text_safety_flags
            .iter()
            .any(|f| f == "CHILD_EXPLOITATION")
    {
        return Err(IntegrationError::forbidden(
            "SAFETY_POLICY_VIOLATION",
            "Content violates safety policy",
            request_id.clone(),
        ));
    }

    if work.trademark_or_deceptive_claim_signal
        || work.text_safety_flags.iter().any(|f| {
            matches!(
                f.as_str(),
                "DECEPTIVE_CLAIM" | "TRADEMARK_INFRINGEMENT" | "FINANCIAL_SCAM" | "SPAM"
            )
        })
    {
        return Err(IntegrationError::forbidden(
            "BRAND_SAFETY_RESTRICTED",
            "Content flagged by brand safety review",
            request_id.clone(),
        ));
    }

    let (is_org, approval_req, approved_by_admin) = match (
        work.is_organization_publication,
        work.organization_approval_required,
        work.publication_approved_by_admin,
    ) {
        (Some(a), Some(b), Some(c)) => (a, b, c),
        _ => {
            return Err(IntegrationError::forbidden(
                "ORGANIZATION_APPROVAL_CONTEXT_UNAVAILABLE",
                "Fail-closed: organization approval context incomplete",
                request_id.clone(),
            ));
        }
    };

    if is_org || approval_req {
        if !approved_by_admin {
            return Err(IntegrationError::forbidden(
                "ORGANIZATION_APPROVAL_REQUIRED",
                "Organization administrator approval is required",
                request_id.clone(),
            ));
        }
        let apr = approval.ok_or_else(|| {
            IntegrationError::forbidden(
                "APPROVAL_REQUIRED",
                "Bound organization approval record is required",
                request_id.clone(),
            )
        })?;
        if apr.invalidated_at.is_some() {
            return Err(IntegrationError::conflict(
                "APPROVAL_INVALIDATED",
                "Organization approval was invalidated",
                request_id.clone(),
                Some("reapprove".to_string()),
            ));
        }
        if apr.organization_id != work.organization_id
            || apr.digest != preview_digest
            || apr.work_id != work.work_id
            || apr.work_revision.as_str() != work.work_revision.as_str()
            || apr.application_id.as_ref() != application_id
            || apr.destination_id != *destination_id
            || apr.audience != audience
        {
            return Err(IntegrationError::conflict(
                "APPROVAL_INVALIDATED",
                "Approval binding mismatch (org, digest, work, revision, app, destination, or audience changed)",
                request_id.clone(),
                Some("reapprove".to_string()),
            ));
        }
    }

    Ok(())
}

pub fn intent_is_confirm(intent: OperationIntent) -> bool {
    matches!(intent, OperationIntent::Confirm)
}
