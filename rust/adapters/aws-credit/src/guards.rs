use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
use ubeeq_credit_reservations::{Error, Result, canonical::hash};
static TOKENS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#[A-Za-z0-9_]+|:[A-Za-z0-9_]+").unwrap());
fn unwrap(input: &str) -> Result<String> {
    let mut s = input.trim();
    while s.starts_with('(') && s.ends_with(')') {
        let mut depth = 0i32;
        let mut whole = true;
        for (i, b) in s.bytes().enumerate() {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
            }
            if depth == 0 && i < s.len() - 1 {
                whole = false;
                break;
            }
            if depth < 0 {
                return Err(Error::invalid("Invalid credit guard parentheses."));
            }
        }
        if !whole {
            break;
        }
        if depth != 0 {
            return Err(Error::invalid("Invalid credit guard parentheses."));
        }
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return Err(Error::invalid("An empty credit delivery guard is invalid."));
    }
    Ok(s.into())
}
/// DynamoDB accepts one condition per item. Combine all captured conditions,
/// renaming placeholders before conjunction and preserving first-seen order.
pub fn combine(input: &[Value]) -> Result<Vec<Value>> {
    let mut groups: Vec<(Value, Vec<String>)> = Vec::new();
    let mut positions = HashMap::new();
    for (index, item) in input.iter().enumerate() {
        let guard = &item["ConditionCheck"];
        if item.as_object().is_none_or(|o| o.len() != 1)
            || guard["TableName"].as_str().is_none_or(str::is_empty)
            || guard["Key"].as_object().is_none_or(|o| o.is_empty())
            || guard["ConditionExpression"]
                .as_str()
                .is_none_or(str::is_empty)
        {
            return Err(Error::invalid(
                "Only explicit point-read condition guards may protect credit delivery.",
            ));
        }
        let id = hash(&json!([guard["TableName"], guard["Key"]]));
        let pos=*positions.entry(id).or_insert_with(||{groups.push((json!({"TableName":guard["TableName"],"Key":guard["Key"],"ExpressionAttributeNames":{},"ExpressionAttributeValues":{}}),Vec::new()));groups.len()-1});
        let (group, expressions) = &mut groups[pos];
        let mut tokens = HashMap::new();
        let mut sequence = 0;
        for (field, prefix) in [
            ("ExpressionAttributeNames", "#"),
            ("ExpressionAttributeValues", ":"),
        ] {
            if let Some(v) = guard.get(field) {
                for (name, value) in v
                    .as_object()
                    .ok_or_else(|| Error::invalid("Invalid credit guard placeholders"))?
                {
                    let alias = format!("{prefix}g{index}_{sequence}");
                    sequence += 1;
                    tokens.insert(name.clone(), alias.clone());
                    group[field][alias] = value.clone();
                }
            }
        }
        let mut used = HashSet::new();
        let mut missing = false;
        let expression = TOKENS.replace_all(
            guard["ConditionExpression"].as_str().unwrap(),
            |caps: &regex::Captures<'_>| {
                let token = &caps[0];
                if let Some(alias) = tokens.get(token) {
                    used.insert(token.to_owned());
                    alias.clone()
                } else {
                    missing = true;
                    token.into()
                }
            },
        );
        if missing {
            return Err(Error::invalid(
                "Credit delivery guard has an unresolved attribute placeholder.",
            ));
        }
        if used.len() != tokens.len() {
            return Err(Error::invalid(
                "Credit delivery guard has unused attribute placeholders.",
            ));
        }
        expressions.push(unwrap(&expression)?);
    }
    Ok(groups
        .into_iter()
        .map(|(mut g, expressions)| {
            g["ConditionExpression"] = json!(if expressions.len() == 1 {
                expressions[0].clone()
            } else {
                expressions
                    .iter()
                    .map(|s| format!("({s})"))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            });
            for field in ["ExpressionAttributeNames", "ExpressionAttributeValues"] {
                if g[field].as_object().unwrap().is_empty() {
                    g.as_object_mut().unwrap().remove(field);
                }
            }
            json!({"ConditionCheck":g})
        })
        .collect())
}
