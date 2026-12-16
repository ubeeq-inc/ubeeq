//! Profile content rules shared by API and rendering hosts.
//!
//! Inputs are untrusted. A normalized slug does not reserve an identity, and
//! a display link is never evidence of permission to fetch its target.

mod links;
mod markup;
pub mod posts;
mod slug;

pub use links::{ProfileLink, ProfileLinkPolicy, normalize_profile_external_links};
pub use markup::{limited_rich_text_to_plain_text, sanitize_limited_rich_text};
pub use slug::{SlugError, SlugPolicy, matches_content_slug, normalize_slug_history};

use std::borrow::Cow;

/// ECMAScript \s includes the byte order mark and excludes NEXT LINE.
pub fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

/// Match String.slice(0, limit) as a well-formed Unicode string. Rust has no
/// lone surrogates. A split surrogate pair occupies one replacement unit.
fn prefix(text: &str, limit: usize) -> (Cow<'_, str>, usize) {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units == limit {
            return (Cow::Borrowed(&text[..i]), units);
        }
        units += c.len_utf16();
        if units > limit {
            let mut fixed = text[..i].to_owned();
            fixed.push(char::REPLACEMENT_CHARACTER);
            return (Cow::Owned(fixed), limit);
        }
    }
    (Cow::Borrowed(text), units)
}
