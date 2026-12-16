use super::{copy_text, either, identifier, object, text_prefix, trim};
use serde_json::{Number, Value};

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Object(_) | Value::Array(_) => true,
    }
}

fn numeric_text(value: &str) -> Option<f64> {
    let text = trim(value);
    if text.is_empty() {
        return Some(0.0);
    }
    let radix = match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'b' | b'B', ..] => 2,
        [b'0', b'o' | b'O', ..] => 8,
        _ => return text.parse().ok(),
    };
    let digits = &text[2..];
    if digits.is_empty() {
        return None;
    }
    digits.chars().try_fold(0.0, |n, c| {
        Some(n * f64::from(radix) + f64::from(c.to_digit(radix)?))
    })
}

// Numeric order mirrors Number() on JSON. Arrays stringify with commas,
// so only an empty array or a single convertible element can be numeric.
fn order(mut value: &Value) -> Option<Value> {
    let mut nested = false;
    while let Some(items) = value.as_array() {
        match items.as_slice() {
            [] => return Some(0.into()),
            [one] => {
                value = one;
                nested = true;
            }
            _ => return None,
        }
    }
    let n = match value {
        Value::Null => 0.0,
        Value::Bool(v) if !nested => f64::from(u8::from(*v)),
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => numeric_text(text)?,
        _ => return None,
    };
    if !n.is_finite() {
        return None;
    }
    let n = n.floor().max(0.0);
    if n <= 9_007_199_254_740_991.0 {
        Some((n as u64).into())
    } else {
        Number::from_f64(n).map(Value::Number)
    }
}

fn set_order(output: &mut Value, key: &str, input: Option<&Value>) {
    if let Some(n) = input.and_then(order) {
        output[key] = n;
    }
}

fn credit(output: &mut Value, input: &Value) {
    let Some(label) = identifier(&input["credit"]["label"]) else {
        return;
    };
    let mut data = object();
    data["label"] = text_prefix(label, 300).into();
    copy_text(&mut data, &input["credit"], "url", 2_048, true);
    output["credit"] = data;
}

fn role(output: &mut Value, input: &Value) {
    copy_text(output, input, "role", 80, true);
    set_order(output, "order", input.get("order"));
}

fn comparison(input: &Value) -> Option<Value> {
    let row = either(input, "comparisonItem", "item");
    let media = identifier(either(row, "mediaId", "assetId"))?;
    let mut item = object();
    item["mediaId"] = media.into();
    role(&mut item, row);
    copy_text(&mut item, row, "caption", 2_000, true);
    credit(&mut item, row);
    let mut result = object();
    role(&mut result, input);
    copy_text(&mut result, input, "type", 80, true);
    result["comparisonItem"] = item;
    Some(result)
}

/// Preserve input order, duplicate references, explicit false and the
/// distinction between absent and null positions. The host supplies
/// the historical discovery default. No visibility policy is applied.
pub fn parse_stored_post_media_references(input: &Value, default_discoverable: bool) -> Vec<Value> {
    let Some(rows) = input.as_array() else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let id = identifier(either(row, "mediaId", "assetId"))?;
            let mut result = object();
            result["mediaId"] = id.into();
            result["discoverable"] = row
                .get("discoverable")
                .map_or(default_discoverable, truthy)
                .into();
            set_order(
                &mut result,
                "sortOrder",
                row.get("sortOrder").or_else(|| row.get("position")),
            );
            copy_text(&mut result, row, "caption", 2_000, false);
            credit(&mut result, row);
            if let Some(other) = comparison(&row["comparison"]) {
                result["comparison"] = other;
            }
            Some(result)
        })
        .collect()
}
