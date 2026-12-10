use aws_sdk_dynamodb::types::{
    AttributeValue, ConditionCheck, Delete, Put, TransactWriteItem, Update,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use ubeeq_credit_reservations::{Error, Result};
pub(crate) type Item = HashMap<String, AttributeValue>;
pub(crate) fn item(value: &Value) -> Result<Item> {
    value
        .as_object()
        .ok_or_else(|| Error::invalid("A DynamoDB document object is required"))?
        .iter()
        .map(|(k, v)| Ok((k.clone(), attribute(v)?)))
        .collect()
}
fn attribute(v: &Value) -> Result<AttributeValue> {
    Ok(match v {
        Value::Null => AttributeValue::Null(true),
        Value::Bool(v) => AttributeValue::Bool(*v),
        Value::Number(v) => AttributeValue::N(v.to_string()),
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
                .map_err(|_| Error::invalid("Invalid DynamoDB number"))?;
            if !n.is_finite() {
                return Err(Error::invalid("Invalid DynamoDB number"));
            }
            if n.fract() == 0. && n.abs() <= 9_007_199_254_740_991. {
                json!(n as i64)
            } else {
                json!(n)
            }
        }
        AttributeValue::L(v) => Value::Array(v.into_iter().map(value).collect::<Result<_>>()?),
        AttributeValue::M(v) => document(v)?,
        _ => return Err(Error::invalid("A plain JSON DynamoDB document is required")),
    })
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| Error::invalid(format!("Missing DynamoDB {key}")))
}
fn names(v: &Value) -> Result<Option<HashMap<String, String>>> {
    v.get("ExpressionAttributeNames")
        .map(|v| {
            v.as_object()
                .ok_or_else(|| Error::invalid("Invalid attribute names"))?
                .iter()
                .map(|(k, v)| {
                    Ok((
                        k.clone(),
                        v.as_str()
                            .ok_or_else(|| Error::invalid("Invalid attribute name"))?
                            .into(),
                    ))
                })
                .collect()
        })
        .transpose()
}
fn values(v: &Value) -> Result<Option<Item>> {
    v.get("ExpressionAttributeValues").map(item).transpose()
}
/// Convert the complete trusted plain-document transaction; unknown outcomes
/// remain failures. Callers must not independently submit individual effects.
pub(crate) fn transaction(v: &Value) -> Result<TransactWriteItem> {
    let object = v
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or_else(|| Error::invalid("Exactly one DynamoDB operation is required"))?;
    let (kind, v) = object.iter().next().unwrap();
    let table = text(v, "TableName")?;
    let condition = v
        .get("ConditionExpression")
        .map(|c| {
            c.as_str()
                .ok_or_else(|| Error::invalid("Invalid condition"))
        })
        .transpose()?
        .map(str::to_owned);
    let built = match kind.as_str() {
        "Put" => TransactWriteItem::builder().put(
            Put::builder()
                .table_name(table)
                .set_item(Some(item(&v["Item"])?))
                .set_condition_expression(condition)
                .set_expression_attribute_names(names(v)?)
                .set_expression_attribute_values(values(v)?)
                .build()
                .map_err(|e| Error::invalid(e.to_string()))?,
        ),
        "Update" => TransactWriteItem::builder().update(
            Update::builder()
                .table_name(table)
                .set_key(Some(item(&v["Key"])?))
                .update_expression(text(v, "UpdateExpression")?)
                .set_condition_expression(condition)
                .set_expression_attribute_names(names(v)?)
                .set_expression_attribute_values(values(v)?)
                .build()
                .map_err(|e| Error::invalid(e.to_string()))?,
        ),
        "Delete" => TransactWriteItem::builder().delete(
            Delete::builder()
                .table_name(table)
                .set_key(Some(item(&v["Key"])?))
                .set_condition_expression(condition)
                .set_expression_attribute_names(names(v)?)
                .set_expression_attribute_values(values(v)?)
                .build()
                .map_err(|e| Error::invalid(e.to_string()))?,
        ),
        "ConditionCheck" => TransactWriteItem::builder().condition_check(
            ConditionCheck::builder()
                .table_name(table)
                .set_key(Some(item(&v["Key"])?))
                .condition_expression(text(v, "ConditionExpression")?)
                .set_expression_attribute_names(names(v)?)
                .set_expression_attribute_values(values(v)?)
                .build()
                .map_err(|e| Error::invalid(e.to_string()))?,
        ),
        _ => return Err(Error::invalid("Unsupported DynamoDB operation")),
    };
    Ok(built.build())
}
