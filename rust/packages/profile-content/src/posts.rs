//! Structural conversion at the post editor boundary.
//!
//! These are the stored shapes of the core block and media parsers. They do
//! not validate URLs, sanitize markup or grant access to referenced objects.
//! Independently check asset ownership, display rights and visibility.
use crate::{prefix, trim};
use serde_json::{Map, Value};

mod blocks;
mod media;

pub use blocks::{ContentBlockInputError, parse_authored_post_blocks, parse_stored_post_blocks};
pub use media::parse_stored_post_media_references;

fn either<'a>(row: &'a Value, primary: &str, fallback: &str) -> &'a Value {
    if row[primary].is_null() {
        &row[fallback]
    } else {
        &row[primary]
    }
}

fn identifier(value: &Value) -> Option<&str> {
    value.as_str().map(trim).filter(|id| !id.is_empty())
}

/// First UTF-16 units of a display field, preserving whitespace. If the
/// boundary splits a pair, return one U+FFFD for the unpaired surrogate.
/// Do not use truncated values as proof of a referenced asset's identity.
pub fn text_prefix(text: &str, units: usize) -> String {
    prefix(text, units).0.into_owned()
}

fn copy_text(target: &mut Value, row: &Value, key: &str, limit: usize, trim_input: bool) {
    if let Some(text) = row[key].as_str() {
        target[key] = Value::String(text_prefix(
            if trim_input { trim(text) } else { text },
            limit,
        ));
    }
}

fn object() -> Value {
    Value::Object(Map::new())
}
