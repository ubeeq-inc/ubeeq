use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlugError {
    InvalidLimit,
    InvalidFallback,
}

#[derive(Clone, Copy, Debug)]
pub struct SlugPolicy<'a> {
    limit: Option<usize>,
    fallback: &'a str,
}

impl<'a> SlugPolicy<'a> {
    /// Validate the same optional length and ASCII fallback as normalizeContentSlug.
    pub fn new(limit: Option<usize>, fallback: &'a str) -> Result<Self, SlugError> {
        if limit.is_some_and(|v| v == 0 || v as u64 > 9_007_199_254_740_991) {
            return Err(SlugError::InvalidLimit);
        }
        if fallback.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }) {
            return Err(SlugError::InvalidFallback);
        }
        Ok(Self { limit, fallback })
    }

    /// Normalize the whole label before applying its limit. A truncated slug
    /// may therefore end in a hyphen. The fallback itself is never truncated.
    pub fn normalize(&self, value: &str) -> String {
        let mut result = String::new();
        let mut separated = false;
        for c in value.chars().flat_map(char::to_lowercase) {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                if separated {
                    result.push('-');
                }
                result.push(c);
                separated = false;
                if let Some(limit) = self.limit
                    && result.len() >= limit
                {
                    result.truncate(limit);
                    break;
                }
            } else {
                separated = !result.is_empty();
            }
        }
        if result.is_empty() {
            self.fallback.into()
        } else {
            result
        }
    }
}

/// Preserve first-seen order. The caller controls how historical aliases
/// are normalized, including when saving already accepted values unchanged.
pub fn normalize_slug_history<'a>(
    values: impl IntoIterator<Item = &'a str>,
    normalize: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|v| !v.is_empty())
        .map(normalize)
        .filter(|v| !v.is_empty() && seen.insert(v.clone()))
        .collect()
}

/// A current slug is already canonical. Only the candidate and historical
/// aliases are normalized.
pub fn matches_content_slug<'a>(
    slug: &str,
    aliases: impl IntoIterator<Item = &'a str>,
    candidate: &str,
    normalize: impl Fn(&str) -> String,
) -> bool {
    let normalized = normalize(candidate);
    !normalized.is_empty()
        && (normalized == slug
            || aliases
                .into_iter()
                .any(|alias| normalize(alias) == normalized))
}
