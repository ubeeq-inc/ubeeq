//! Retained ECMAScript Date.parse behavior without a JavaScript runtime.
//! Grammar follows the Node 22.23.5 / V8 12.4 parser, including its legacy
//! forms. Host timezone conversion is explicit and replaceable.
mod parser;
#[cfg(unix)]
mod system;
use serde_json::Value;
#[cfg(unix)]
pub use system::SystemLocalTime;

/// Converts a wall-clock value, expressed as if its fields were UTC, into UTC.
/// An ambiguous fold chooses the earlier instant; a gap advances through it.
pub trait LocalTime {
    fn to_utc_millis(&self, wall_millis: f64) -> Option<f64>;
}
/// Explicit UTC host. This does not change the process timezone.
pub struct Utc;
impl LocalTime for Utc {
    fn to_utc_millis(&self, value: f64) -> Option<f64> {
        Some(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoercionError;
impl std::fmt::Display for CoercionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cannot convert object to primitive value")
    }
}
impl std::error::Error for CoercionError {}

fn string(value: &Value, array_element: bool) -> Result<String, CoercionError> {
    Ok(match value {
        Value::Null => {
            if array_element {
                String::new()
            } else {
                "null".into()
            }
        }
        Value::Bool(v) => v.to_string(),
        Value::Number(v) => ryu_js::Buffer::new()
            .format(v.as_f64().unwrap_or(f64::NAN))
            .to_owned(),
        Value::String(v) => v.clone(),
        Value::Array(v) => v
            .iter()
            .map(|v| string(v, true))
            .collect::<Result<Vec<_>, _>>()?
            .join(","),
        Value::Object(v) => {
            // Plain JSON objects inherit Object.prototype.toString unless an
            // own non-callable property shadows it. valueOf returns the same
            // object, so that shadowing produces the original TypeError.
            if v.contains_key("toString") {
                return Err(CoercionError);
            }
            "[object Object]".into()
        }
    })
}
/// Missing input represents JavaScript undefined. Non-finite dates return None;
/// a failed original ToString conversion remains a distinct error.
pub fn parse_json(
    value: Option<&Value>,
    local: &impl LocalTime,
) -> Result<Option<f64>, CoercionError> {
    value
        .map(|v| string(v, false).map(|s| parse(&s, local)))
        .transpose()
        .map(Option::flatten)
}
/// Parse an actual string using the retained grammar and ECMAScript TimeClip.
pub fn parse(text: &str, local: &impl LocalTime) -> Option<f64> {
    let p = parser::parse(text)?;
    let y = p.year as i64 - i64::from(p.month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let month = p.month as i64 + if p.month > 2 { -3 } else { 9 };
    let days =
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * month + 2) / 5 + p.day as i64
            - 1
            - 719468;
    let wall = days as f64 * 86400000.
        + p.hour as f64 * 3600000.
        + p.minute as f64 * 60000.
        + p.second as f64 * 1000.
        + p.millis as f64;
    let date = if let Some(offset) = p.offset {
        wall - offset as f64 * 1000.
    } else {
        // The original date cache rejects local values outside TimeClip plus
        // its maximum UTC conversion margin before consulting host rules.
        if wall.abs() > 8_640_000_000_000_000. + 2_592_000_000. {
            return None;
        }
        local.to_utc_millis(wall)?
    };
    (date.is_finite() && date.abs() <= 8_640_000_000_000_000.)
        .then(|| if date == 0. { 0. } else { date.trunc() })
}
