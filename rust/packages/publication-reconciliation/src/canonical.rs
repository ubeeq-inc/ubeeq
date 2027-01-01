//! JSON-only normalization for the public integration contract.
//! Array order is insignificant, but duplicate counts are meaningful.

use crate::Snapshot;
use icu_collator::{Collator, CollatorBorrowed};
use serde_json::Value;
use std::{cmp::Ordering, sync::LazyLock};

static ORDER: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    let locale: icu_locale_core::Locale = "en-US".parse().expect("constant locale");
    Collator::try_new(locale.into(), Default::default()).expect("compiled English collation")
});

/// Match the en-US integration contract, including JS index enumeration.
/// Inputs must be normalized JSON. This text is not the provider-specific
/// ordered input used for stored publication hashes.
pub fn stable_json(snapshot: &Snapshot) -> String {
    object(snapshot)
}

pub(crate) fn value(v: &Value) -> String {
    match v {
        Value::Number(n) => ryu_js::Buffer::new()
            .format_finite(n.as_f64().expect("JSON number"))
            .to_owned(),
        Value::Array(items) => {
            let mut terms = items.iter().map(value).collect::<Vec<_>>();
            terms.sort_by(|a, b| ORDER.compare(a, b));
            format!("[{}]", terms.join(","))
        }
        Value::Object(obj) => object(obj),
        Value::Null | Value::Bool(_) | Value::String(_) => v.to_string(),
    }
}

fn index(key: &str) -> Option<u32> {
    let n = key.parse::<u32>().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

fn object(snapshot: &Snapshot) -> String {
    let mut entries = snapshot.iter().collect::<Vec<_>>();
    entries.sort_by(|(a, _), (b, _)| match (index(a), index(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => ORDER.compare(a, b),
    });
    let mut output = String::from("{");
    for (i, (key, item)) in entries.into_iter().enumerate() {
        if i > 0 {
            output.push(',');
        }
        output.push_str(&serde_json::to_string(key).expect("JSON object key"));
        output.push(':');
        output.push_str(&value(item));
    }
    output.push('}');
    output
}
