//! The public contract sorts object names as UTF-16 before serializing.
//! JSON.stringify then enumerates integer index names in numeric order.
use crate::Error;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

fn index(key: &str) -> Option<u32> {
    let n = key.parse::<u32>().ok()?;
    (n < u32::MAX && n.to_string() == key).then_some(n)
}
fn compare(a: &str, b: &str) -> Ordering {
    match (index(a), index(b)) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.encode_utf16().cmp(b.encode_utf16()),
    }
}

fn encode(item: &Value, out: &mut String) -> Result<(), Error> {
    match item {
        Value::Array(list) => {
            out.push('[');
            for (i, v) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                encode(v, out)?;
            }
            out.push(']');
        }
        Value::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            entries.sort_unstable_by(|left, right| compare(left.0, right.0));
            out.push('{');
            for (i, (key, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                out.push_str(&serde_json::to_string(key).map_err(|_| Error::InvalidJson)?);
                out.push(':');
                encode(v, out)?;
            }
            out.push('}');
        }
        Value::Number(n) => {
            let value = n
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or(Error::InvalidJson)?;
            out.push_str(ryu_js::Buffer::new().format_finite(value));
        }
        _ => out.push_str(&item.to_string()),
    }
    Ok(())
}

/// Serialize the public finite JSON representation used by image reviews.
pub fn canonical_json(value: &Value) -> Result<String, Error> {
    let mut out = String::new();
    encode(value, &mut out)?;
    Ok(out)
}

/// Match the saved publication image fingerprint for a JSON value.
pub fn fingerprint(value: &Value) -> Result<String, Error> {
    use std::fmt::Write;
    let digest = Sha256::digest(canonical_json(value)?.as_bytes());
    let mut text = String::with_capacity(64);
    for byte in digest {
        write!(text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(text)
}
