//! Pure DeviantArt metadata contracts. These functions only interpret
//! supplied evidence or prepare fields. No method authenticates a user,
//! authorizes a destination, transmits a request or infers consent.
pub mod defaults;
pub mod description;
pub mod display;
pub mod gallery;
mod observation;
pub mod order;
pub mod placement;
pub mod preset;
pub mod review;
pub use observation::{PublicAiLabels, public_ai_labels};

/// WhiteSpace and LineTerminator in ECMAScript. Rust's is_whitespace
/// includes NEXT LINE but omits the byte-order mark.
fn whitespace(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}
fn trim(value: &str) -> &str {
    value.trim_matches(whitespace)
}
