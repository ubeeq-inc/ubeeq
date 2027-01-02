//! Local publication preflight for a single destination. The host selects
//! the policy and supplies current account facts. No provider calls, durable
//! changes or authorization grants are made by a review.
mod contract;
pub mod discord;
pub mod fanvue;
pub use contract::*;
use std::collections::BTreeSet;

fn block(code: &'static str, message: impl Into<String>) -> Issue {
    Issue {
        code,
        severity: Severity::Blocking,
        message: message.into(),
    }
}

// The reference messages use en-US grouping and JS UTF-16 string lengths.
fn grouped(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (index, c) in text.char_indices() {
        if index > 0 && (text.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn accepts(pattern: &str, mime: &str) -> bool {
    pattern == mime || (pattern.ends_with("/*") && mime.starts_with(&pattern[..pattern.len() - 1]))
}

fn media_issues(issues: &mut Vec<Issue>, label: &str, limits: &Media, input: &Input) {
    if let Some(max) = limits.maximum_items
        && input.item_count.is_some_and(|n| n > max)
    {
        issues.push(block(
            "maximum_items_exceeded",
            format!("{label} allows at most {max} items in this publication."),
        ));
    }
    if let Some(max) = limits.maximum_caption_characters
        && input
            .caption
            .as_ref()
            .is_some_and(|s| s.encode_utf16().count() as u64 > max)
    {
        issues.push(block(
            "caption_too_long",
            format!(
                "{label} captions are limited to {} characters.",
                grouped(max)
            ),
        ));
    }
    if let Some(patterns) = &limits.allowed_mime_types
        && !patterns.is_empty()
        && input
            .mime_types
            .iter()
            .any(|mime| !patterns.iter().any(|p| accepts(p, mime)))
    {
        issues.push(block(
            "unsupported_mime_type",
            format!("{label} does not support one or more selected media file types."),
        ));
    }
    if let Some(max) = limits.maximum_bytes
        && input.bytes.is_some_and(|n| n > max)
    {
        const UNIT: u64 = 1024 * 1024;
        let mb = max / UNIT + u64::from(max % UNIT >= UNIT / 2);
        issues.push(block(
            "asset_too_large",
            format!("{label} supports files up to {mb} MB."),
        ));
    }
}

fn static_checks(input: &Input, policy: &Policy) -> Checks {
    let label = &policy.label;
    let mut issues = Vec::new();
    if policy
        .limits
        .rollout
        .as_ref()
        .is_some_and(|r| r.state == "configuration_required")
    {
        issues.push(block(
            "configuration_required",
            format!("{label} has not been configured for this deployment."),
        ));
    }
    let mut seen = BTreeSet::new();
    match input.intent {
        Intent::Announce if !policy.announce => {
            issues.push(block(
                "unsupported_operation",
                format!("{label} cannot announce this publication."),
            ));
        }
        Intent::Publish => {
            let mut unsupported = false;
            for media in &input.media_types {
                if !seen.insert(media) || policy.publish.get(media) == Some(&true) {
                    continue;
                }
                if !unsupported {
                    issues.push(block(
                        "unsupported_operation",
                        format!("{label} cannot publish one or more selected Work types."),
                    ));
                    unsupported = true;
                }
                issues.push(block(
                    "unsupported_media",
                    format!("{label} does not support publishing {media} Works."),
                ));
            }
        }
        _ => {}
    }
    if input.media_types.iter().any(|v| v == "carousel")
        && policy.ai_label.carousel_precision == Precision::WholeCarousel
        && input
            .ai_disclosures
            .windows(2)
            .any(|pair| pair[0] != pair[1])
    {
        issues.push(Issue{code:"mixed_ai_carousel", severity:Severity::Warning, message:format!("{label} can disclose AI provenance only for the whole carousel. Its parent publication will use one disclosure for mixed assets.")});
    }
    if let Some(media) = &policy.limits.media {
        media_issues(&mut issues, label, media, input);
    }
    Checks::new(issues)
}

fn admission_checks(facts: &Admission, policy: &Policy) -> Checks {
    let label = &policy.label;
    let mut issues = Vec::new();
    if let Some(state) = facts.connection_state
        && state != Connection::Connected
    {
        let message = match state {
            Connection::AuthenticationRequired => format!("Reconnect {label} before publishing."),
            Connection::RateLimited => format!("{label} is rate limited; wait before retrying."),
            _ => format!("{label} is not ready for publishing. Review its connection."),
        };
        issues.push(block("account_not_ready", message));
    }
    let granted: BTreeSet<_> = facts.granted_scopes.iter().collect();
    if facts.required_scopes.iter().any(|s| !granted.contains(s)) {
        issues.push(block(
            "missing_scope",
            format!("{label} needs additional permission before publishing."),
        ));
    }
    if facts.policy_blocked {
        issues.push(block(
            "policy_blocked",
            "This integration action is blocked by an active safety hold.",
        ));
    }
    if let Some(access) = &policy.limits.access {
        for (needed, attested, code, what) in [
            (
                access.requires_rights_attestation,
                facts.rights_attested,
                "rights_attestation_required",
                "a rights",
            ),
            (
                access.requires_adult_attestation,
                facts.adult_attested,
                "adult_attestation_required",
                "an adult-participant",
            ),
            (
                access.requires_consent_attestation,
                facts.consent_attested,
                "consent_attestation_required",
                "a consent",
            ),
        ] {
            if needed && !attested {
                issues.push(block(
                    code,
                    format!("{label} requires {what} attestation before publishing."),
                ));
            }
        }
    }
    Checks::new(issues)
}

/// Match the public integration package's order, severities and review text.
/// An unblocked static review can have `admission.checked == false`. Workers
/// must independently recheck authority and destination at dispatch.
pub fn review(input: &Input, policy: &Policy) -> Review {
    let static_checks = static_checks(input, policy);
    let admission = AdmissionResult {
        checked: input.admission.is_some(),
        checks: input.admission.as_ref().map_or_else(
            || Checks::new(Vec::new()),
            |facts| admission_checks(facts, policy),
        ),
    };
    Review {
        platform: input.platform.clone(),
        intent: input.intent,
        ok: static_checks.ok && admission.checks.ok,
        issues: static_checks
            .issues
            .iter()
            .chain(&admission.checks.issues)
            .cloned()
            .collect(),
        static_checks,
        admission,
    }
}

#[cfg(test)]
mod tests;
