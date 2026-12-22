//! Portable content-v1 uses JavaScript array-index enumeration followed
//! by locale-sorted object keys. Keep this distinct from ledger identities.
use super::*;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::locale;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

fn index(s: &str) -> Option<u32> {
    let n = s.parse::<u32>().ok()?;
    (n < u32::MAX && n.to_string() == s).then_some(n)
}
fn order(a: &str, b: &str, collator: &CollatorBorrowed<'_>) -> Ordering {
    match (index(a), index(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => collator.compare(a, b),
    }
}
fn quote(s: &str, text: &mut String) -> Result<()> {
    text.push_str(&serde_json::to_string(s).map_err(|_| Error::InvalidJson)?);
    Ok(())
}
fn append(v: &Value, text: &mut String, c: &CollatorBorrowed<'_>, depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(Error::Budget);
    }
    match v {
        Value::Object(m) => {
            let mut keys = m.keys().collect::<Vec<_>>();
            keys.sort_by(|a, b| order(a, b, c));
            text.push('{');
            let mut previous: Option<&str> = None;
            for k in keys {
                if let Some(last) = previous {
                    // Equal collation weights need the original insertion
                    // order, which an arbitrary JSON map cannot prove.
                    if order(last, k, c).is_eq() {
                        return Err(Error::InvalidManifest);
                    }
                    text.push(',')
                }
                previous = Some(k);
                quote(k, text)?;
                text.push(':');
                append(&m[k], text, c, depth + 1)?;
            }
            text.push('}');
        }
        Value::Array(a) => {
            text.push('[');
            for (n, v) in a.iter().enumerate() {
                if n > 0 {
                    text.push(',')
                }
                append(v, text, c, depth + 1)?
            }
            text.push(']')
        }
        Value::String(s) => quote(s, text)?,
        Value::Number(n) => {
            text.push_str(ryu_js::Buffer::new().format(n.as_f64().ok_or(Error::InvalidJson)?))
        }
        Value::Bool(v) => text.push_str(if *v { "true" } else { "false" }),
        Value::Null => text.push_str("null"),
    }
    Ok(())
}
pub(super) fn fingerprint(manifest: &Value, target: &Value, bindings: &Value) -> Result<String> {
    let c = Collator::try_new(locale!("en-US").into(), Default::default())
        .map_err(|_| Error::InvalidManifest)?;
    let mut s = String::from("{\"bindings\":");
    append(bindings, &mut s, &c, 1)?;
    s.push_str(",\"manifest\":");
    append(manifest, &mut s, &c, 1)?;
    s.push_str(",\"target\":");
    append(target, &mut s, &c, 1)?;
    s.push('}');
    Ok(Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
