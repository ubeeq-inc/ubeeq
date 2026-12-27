use super::{Error, Result};
use icu_collator::{Collator, CollatorBorrowed};
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::OnceLock;

fn index(key: &str) -> Option<u32> {
    let n = key.parse::<u32>().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}
fn encode(value: &Value, order: &CollatorBorrowed<'static>, depth: u8) -> Result<String> {
    let next = depth
        .checked_add(1)
        .filter(|v| *v <= 128)
        .ok_or(Error::InvalidSnapshot)?;
    match value {
        Value::Array(items) => {
            let mut values = items
                .iter()
                .map(|v| encode(v, order, next))
                .collect::<Result<Vec<_>>>()?;
            values.sort_by(|a, b| order.compare(a, b));
            Ok(format!("[{}]", values.join(",")))
        }
        Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            // Object.fromEntries followed by JSON.stringify enumerates
            // canonical array indices first, even after locale sorting.
            keys.sort_by(|a, b| match (index(a), index(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => order.compare(a, b),
            });
            let mut out = String::from("{");
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                out.push_str(&serde_json::to_string(k).map_err(|_| Error::InvalidSnapshot)?);
                out.push(':');
                out.push_str(&encode(&map[k], order, next)?);
            }
            out.push('}');
            Ok(out)
        }
        Value::Number(n) => Ok(ryu_js::Buffer::new()
            .format(n.as_f64().ok_or(Error::InvalidSnapshot)?)
            .to_owned()),
        _ => serde_json::to_string(value).map_err(|_| Error::InvalidSnapshot),
    }
}

/// The integration contract sorts array elements by their normalized JSON
/// strings. This differs from preserving the order of an ordinary JSON array.
pub fn stable_json(value: &Value) -> Result<String> {
    static ORDER: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    let compare = ORDER
        .get_or_init(|| {
            Collator::try_new(icu_locale_core::locale!("en-US").into(), Default::default()).ok()
        })
        .as_ref()
        .ok_or(Error::InvalidLocale)?;
    encode(value, compare, 0)
}
