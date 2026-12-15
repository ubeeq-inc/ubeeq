use super::{prefix, trim};
use serde::Serialize;
use serde_json::Value;
use url::Url;

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct ProfileLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug)]
pub struct ProfileLinkPolicy<'a> {
    pub allow_custom: bool,
    /// Ordered by preference. A recognized label requires an exact host
    /// or subdomain match even when custom labels are permitted.
    pub domains_by_label: &'a [(&'a str, &'a [&'a str])],
    pub max_links: Option<usize>,
}

fn text(value: &Value, limit: usize) -> Option<String> {
    let text = trim(value.as_str()?);
    (!text.is_empty()).then(|| prefix(text, limit).0.into_owned())
}

/// For display only. Never use this check as outbound request authorization.
pub fn normalize_profile_external_links(
    value: &Value,
    policy: ProfileLinkPolicy<'_>,
) -> Vec<ProfileLink> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    // Invalid entries consume slots. This bounds the work even for lists
    // containing mostly malformed inputs.
    items
        .iter()
        .take(policy.max_links.unwrap_or(12))
        .filter_map(|entry| {
            let url = Url::parse(&text(&entry["url"], 1000)?).ok()?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return None;
            }
            let host = url.host_str()?;
            let submitted = text(&entry["label"], 80).unwrap_or_else(|| host.to_owned());
            let lower = submitted.to_lowercase();
            let label = match policy
                .domains_by_label
                .iter()
                .find(|(k, _)| k.to_lowercase() == lower)
            {
                Some((label, domains)) => {
                    if !domains.iter().any(|domain| {
                        let domain = domain.to_lowercase();
                        host == domain
                            || host
                                .strip_suffix(&domain)
                                .is_some_and(|prefix| prefix.ends_with('.'))
                    }) {
                        return None;
                    }
                    (*label).to_owned()
                }
                None if policy.allow_custom => submitted,
                None => return None,
            };
            Some(ProfileLink {
                label,
                url: url.into(),
            })
        })
        .collect()
}
