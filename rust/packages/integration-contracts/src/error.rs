use crate::ids::{NonEmptyString, RequestId};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Canonical HTTP and domain error envelope matching OpenAPI `IntegrationError`.
///
/// `nextAction` is always serialized (emitted as `null` when `None`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationError {
    pub code: NonEmptyString,
    pub message: NonEmptyString,
    pub retryable: bool,
    pub request_id: RequestId,
    pub next_action: Option<String>,
}

impl IntegrationError {
    pub fn new(
        code: &str,
        message: impl Into<String>,
        retryable: bool,
        request_id: RequestId,
        next_action: Option<String>,
    ) -> Self {
        let safe_code = NonEmptyString::try_new(code).unwrap_or_else(|_| {
            NonEmptyString::try_new("INTERNAL_ERROR").expect("non-empty literal")
        });
        let raw_msg = message.into();
        let safe_msg = NonEmptyString::try_new(if raw_msg.trim().is_empty() {
            "Integration request failed".to_string()
        } else {
            raw_msg
        })
        .expect("non-empty message");

        Self {
            code: safe_code,
            message: safe_msg,
            retryable,
            request_id,
            next_action,
        }
    }

    pub fn bad_request(code: &str, message: impl Into<String>, request_id: RequestId) -> Self {
        Self::new(code, message, false, request_id, None)
    }

    pub fn unauthorized(code: &str, message: impl Into<String>, request_id: RequestId) -> Self {
        Self::new(
            code,
            message,
            false,
            request_id,
            Some("authenticate".to_string()),
        )
    }

    pub fn forbidden(code: &str, message: impl Into<String>, request_id: RequestId) -> Self {
        Self::new(code, message, false, request_id, None)
    }

    pub fn not_found(code: &str, message: impl Into<String>, request_id: RequestId) -> Self {
        Self::new(code, message, false, request_id, None)
    }

    pub fn conflict(
        code: &str,
        message: impl Into<String>,
        request_id: RequestId,
        next_action: Option<String>,
    ) -> Self {
        Self::new(code, message, false, request_id, next_action)
    }

    pub fn unprocessable_entity(
        code: &str,
        message: impl Into<String>,
        request_id: RequestId,
    ) -> Self {
        Self::new(code, message, false, request_id, None)
    }

    pub fn too_many_requests(
        code: &str,
        message: impl Into<String>,
        request_id: RequestId,
    ) -> Self {
        Self::new(
            code,
            message,
            true,
            request_id,
            Some("wait_for_cooldown".to_string()),
        )
    }

    pub fn service_unavailable(
        code: &str,
        message: impl Into<String>,
        request_id: RequestId,
    ) -> Self {
        Self::new(code, message, true, request_id, Some("retry".to_string()))
    }

    pub fn http_status(&self) -> u16 {
        match self.code.as_str() {
            "BAD_REQUEST"
            | "INVALID_INPUT"
            | "INVALID_IDEMPOTENCY_KEY"
            | "MISSING_IF_MATCH"
            | "INVALID_IF_MATCH"
            | "INVALID_RETURN_PATH"
            | "INVALID_URL"
            | "INVALID_SECRET_REF"
            | "MISSING_APPLICATION_ID"
            | "MISSING_CREDENTIAL_SECRET"
            | "MISSING_INSTALLATION_ID"
            | "MISSING_CHALLENGE"
            | "RECONCILE_UNAVAILABLE"
            | "PAYLOAD_TOO_LARGE"
            | "CANONICAL_JSON_NON_FINITE"
            | "CANONICAL_JSON_NUMBER"
            | "CANONICAL_JSON_STRING"
            | "CANONICAL_JSON_KEY" => 400,
            "UNAUTHORIZED"
            | "UNAUTHENTICATED"
            | "WEBHOOK_SIGNATURE_INVALID"
            | "OAUTH_STATE_INVALID" => 401,
            "FORBIDDEN"
            | "FEATURE_DISABLED"
            | "POLICY_BLOCKED"
            | "PLAN_REQUIRED"
            | "APPROVAL_REQUIRED"
            | "AUTHORITY_REVOKED"
            | "AUTHORITY_DENIED"
            | "IDENTITY_CHECK_FAILED"
            | "OAUTH_CONSENT_DENIED"
            | "CROSS_TENANT_ACCESS_FORBIDDEN"
            | "CROSS_TENANT_SHARING_FORBIDDEN"
            | "SHARED_ADMIN_AUTHORITY_REQUIRED"
            | "MISSING_GRANTED_SCOPES"
            | "TEST_MODE_MISMATCH"
            | "INTEGRATION_HOLD_ACTIVE"
            | "REGIONAL_POLICY_BLOCKED"
            | "VIOLENCE_OR_EXPLOITATION_BLOCKED"
            | "EXPLICIT_SEXUAL_CONTENT_PROHIBITED"
            | "ADULT_SUBJECT_ASSURANCE_MISSING"
            | "AGE_ASSURANCE_HOLD"
            | "RIGHTS_OR_CONSENT_MISSING"
            | "SAFETY_POLICY_VIOLATION"
            | "BRAND_SAFETY_RESTRICTED"
            | "ORGANIZATION_APPROVAL_CONTEXT_UNAVAILABLE"
            | "ORGANIZATION_APPROVAL_REQUIRED"
            | "MEDIA_RIGHTS_MISSING"
            | "PRIVATE_ORIGINAL_PUBLIC_URL_FORBIDDEN"
            | "SECRET_SCOPE_MISMATCH"
            | "SECRET_REVOKED"
            | "SECRET_DECRYPT_FAILED"
            | "CRYPTO_RNG_FAILED"
            | "CRYPTO_KEY_INVALID"
            | "CRYPTO_SEAL_FAILED"
            | "CRYPTO_ENVELOPE_TOO_LARGE"
            | "CRYPTO_ENVELOPE_FORMAT"
            | "CRYPTO_BAD_IV"
            | "CRYPTO_BAD_TAG"
            | "CRYPTO_BAD_CIPHERTEXT"
            | "CRYPTO_AUTH_FAILED" => 403,
            "NOT_FOUND"
            | "WORK_NOT_FOUND"
            | "ASSET_NOT_FOUND"
            | "SECRET_NOT_FOUND"
            | "PROVIDER_NOT_FOUND"
            | "INSTALLATION_NOT_FOUND" => 404,
            "CONFLICT"
            | "IDEMPOTENCY_KEY_CONFLICT"
            | "PRECONDITION_FAILED"
            | "STALE_REVISION"
            | "STALE_LEASE"
            | "LEASE_HELD"
            | "REFRESH_IN_PROGRESS"
            | "JOB_NOT_DUE"
            | "INVALID_CONDITION"
            | "IDENTITY_MISMATCH"
            | "ISSUER_MISMATCH"
            | "APPLICATION_BOUND"
            | "OAUTH_STATE_ALREADY_USED"
            | "OAUTH_STATE_EXPIRED"
            | "CONNECTION_DISCONNECTED"
            | "UNCERTAIN_REQUIRES_RECONCILE"
            | "INVALID_STATE_TRANSITION"
            | "PREVIEW_EXPIRED"
            | "DIGEST_MISMATCH"
            | "APPROVAL_INVALIDATED"
            | "APPROVAL_BINDING_MISMATCH"
            | "ORGANIZATION_MISMATCH"
            | "AMBIGUOUS_INSTALLATION" => 409,
            "UNPROCESSABLE_ENTITY"
            | "UNSUPPORTED_OPERATION"
            | "UNSUPPORTED_AUDIENCE"
            | "UNSUPPORTED_REGISTRATION_MODE"
            | "MISSING_DECLARATION"
            | "PROVIDER_MISMATCH"
            | "PROVIDER_NOT_REGISTERED"
            | "CAPABILITY_UNAVAILABLE"
            | "MANAGED_APP_NOT_CONFIGURED"
            | "APPROVAL_WORK_REQUIRED"
            | "MEDIA_DIGEST_MISMATCH"
            | "MEDIA_POLICY_VIOLATION" => 422,
            "RATE_LIMITED" | "TOO_MANY_REQUESTS" | "QUOTA_EXHAUSTED" => 429,
            _ if self.retryable => 503,
            _ => 500,
        }
    }
}

impl fmt::Display for IntegrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] {} (requestId={})",
            self.code, self.message, self.request_id
        )
    }
}

impl std::error::Error for IntegrationError {}
