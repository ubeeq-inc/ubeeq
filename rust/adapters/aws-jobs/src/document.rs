use aws_sdk_dynamodb::types::AttributeValue;
use serde_json::{Value, json};
use std::collections::HashMap;
use ubeeq_durable_jobs::{Error, Result};
pub(crate) type Item = HashMap<String, AttributeValue>;
pub(crate) fn item(value: &Value) -> Result<Item> {
    value
        .as_object()
        .ok_or_else(|| Error::external("A DynamoDB document object is required"))?
        .iter()
        .map(|(k, v)| Ok((k.clone(), attribute(v)?)))
        .collect()
}
pub(crate) fn attribute(v: &Value) -> Result<AttributeValue> {
    Ok(match v {
        Value::Null => AttributeValue::Null(true),
        Value::Bool(v) => AttributeValue::Bool(*v),
        Value::Number(v) => {
            let n = v
                .as_f64()
                .ok_or_else(|| Error::external("Invalid JSON number."))?;
            let number = ryu_js::Buffer::new().format(n).to_owned();
            if n.abs() > 9_007_199_254_740_991. {
                return Err(Error::external(format!(
                    "Number {number} is {} than Number.{}_SAFE_INTEGER. Use NumberValue from @aws-sdk/lib-dynamodb.",
                    if n > 0. { "greater" } else { "lesser" },
                    if n > 0. { "MAX" } else { "MIN" }
                )));
            }
            AttributeValue::N(number)
        }
        Value::String(v) => AttributeValue::S(v.clone()),
        Value::Array(v) => AttributeValue::L(v.iter().map(attribute).collect::<Result<_>>()?),
        Value::Object(_) => AttributeValue::M(item(v)?),
    })
}
pub(crate) fn document(v: Item) -> Result<Value> {
    Ok(Value::Object(
        v.into_iter()
            .map(|(k, v)| Ok((k, value(v)?)))
            .collect::<Result<_>>()?,
    ))
}
fn value(v: AttributeValue) -> Result<Value> {
    Ok(match v {
        AttributeValue::Null(true) => Value::Null,
        AttributeValue::Bool(v) => json!(v),
        AttributeValue::S(v) => json!(v),
        AttributeValue::N(v) => {
            let n: f64 = v
                .parse()
                .map_err(|_| Error::external("Invalid DynamoDB number"))?;
            if !n.is_finite() {
                return Err(Error::external("Invalid DynamoDB number"));
            }
            if n.fract() == 0. && n.abs() <= 9_007_199_254_740_991. {
                json!(n as i64)
            } else {
                json!(n)
            }
        }
        AttributeValue::L(v) => Value::Array(v.into_iter().map(value).collect::<Result<_>>()?),
        AttributeValue::M(v) => document(v)?,
        _ => {
            return Err(Error::external(
                "A plain JSON DynamoDB document is required",
            ));
        }
    })
}

fn value_bytes(value: &AttributeValue) -> Result<usize> {
    Ok(match value {
        AttributeValue::S(v) => v.len(),
        AttributeValue::N(v) => {
            let coefficient = v.split(['e', 'E']).next().unwrap();
            let digits = coefficient.trim_start_matches(['+', '-']).replace('.', "");
            let digits = digits.trim_start_matches('0').trim_end_matches('0');
            digits.len().max(1).div_ceil(2) + 1 + usize::from(v.starts_with('-'))
        }
        AttributeValue::Bool(_) | AttributeValue::Null(_) => 1,
        AttributeValue::L(v) => {
            3 + v
                .iter()
                .map(|v| Ok(1 + value_bytes(v)?))
                .collect::<Result<Vec<_>>>()?
                .iter()
                .sum::<usize>()
        }
        AttributeValue::M(v) => {
            3 + v
                .iter()
                .map(|(k, v)| Ok(k.len() + 1 + value_bytes(v)?))
                .collect::<Result<Vec<_>>>()?
                .iter()
                .sum::<usize>()
        }
        _ => {
            return Err(Error::external(
                "An unsupported physical AttributeValue cannot be budgeted.",
            ));
        }
    })
}
pub(crate) fn check_budget(value: &Value) -> Result<()> {
    let item = item(value)?;
    let bytes = item
        .iter()
        .map(|(k, v)| Ok(k.len() + value_bytes(v)?))
        .collect::<Result<Vec<_>>>()?
        .iter()
        .sum::<usize>();
    if bytes > 400 * 1024 {
        Err(Error::external(
            "The full physical repository record exceeds the Dynamo item budget.",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_size_uses_utf8_values_and_original_nested_attribute_overheads() {
        let v = json!({"a":"x".repeat(409599)});
        assert!(check_budget(&v).is_ok());
        let v = json!({"a":"x".repeat(409600)});
        assert!(check_budget(&v).is_err());
        assert_eq!(
            value_bytes(&attribute(&json!({"é":[true,null,-0.0,1e-7]})).unwrap()).unwrap(),
            3 + 2 + 1 + 3 + (1 + 1) + (1 + 1) + (1 + 2) + (1 + 2)
        );
        assert!(matches!(attribute(&json!(-0.0)).unwrap(),AttributeValue::N(v) if v=="0"));
        assert!(
            attribute(&json!(9_007_199_254_740_992u64))
                .unwrap_err()
                .message
                .contains("MAX_SAFE_INTEGER")
        );
    }
}
