//! Authority-bound historical imports. A preview describes private candidates
//! only. Neither listing a source nor accepting a preview authorizes publishing.
pub mod activity;
mod bounded;
pub mod preview;
mod privacy;
mod scope;
mod source;

pub use scope::{Candidate, Exclusion, ExpectedPreview, Scope, require_preview};
pub use source::{
    Author, Container, Discovery, Listing, Provider, ReadError, Source, SourceKind, SourceReader,
    Sources, VerifiedSources,
};
#[cfg(unix)]
pub use ubeeq_ecmascript_date::SystemLocalTime;
pub use ubeeq_ecmascript_date::{LocalTime, Utc};

#[derive(Debug, PartialEq, Eq)]
pub enum Invalid {
    Scope,
    Preview,
    Sources,
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Scope => "Announcement imports require explicit bounded sources, authors, dates and execution limits.",
            Self::Preview => "The import preview is expired, changed or outside the authorized scope.",
            Self::Sources => "The source listing does not match this request.",
        })
    }
}
impl std::error::Error for Invalid {}

fn valid_text(s: &str, maximum: usize) -> bool {
    // ECMAScript trim includes BOM but not NEXT LINE.
    !s.trim_matches(|ch: char| ch == '\u{feff}' || ch != '\u{85}' && ch.is_whitespace())
        .is_empty()
        && s.encode_utf16().count() <= maximum
}

#[cfg(test)]
mod tests;
