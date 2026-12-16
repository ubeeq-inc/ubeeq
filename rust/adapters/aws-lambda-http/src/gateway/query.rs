use super::{Error, Value, Version};
use http::Uri;

fn component(value: &str, target: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            target.push(char::from(byte));
        } else {
            target.push('%');
            target.push(char::from(HEX[usize::from(byte >> 4)]));
            target.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

fn rest(event: &Value) -> Result<String, Error> {
    let multi = &event["multiValueQueryStringParameters"];
    let single = &event["queryStringParameters"];
    if (!multi.is_null() && !multi.is_object()) || (!single.is_null() && !single.is_object()) {
        return Err(Error::InvalidTarget);
    }
    let mut query = String::new();
    let mut append = |name: &str, v: &Value| -> Result<(), Error> {
        if !query.is_empty() {
            query.push('&');
        }
        component(name, &mut query);
        query.push('=');
        component(v.as_str().ok_or(Error::InvalidTarget)?, &mut query);
        Ok(())
    };
    if let Some(rows) = multi.as_object() {
        for (key, values) in rows {
            let values = values.as_array().ok_or(Error::InvalidTarget)?;
            for value in values {
                append(key, value)?;
            }
            if let Some(extra) = single.get(key).filter(|v| !values.contains(v)) {
                append(key, extra)?;
            }
        }
    }
    if let Some(rows) = single.as_object() {
        for (key, value) in rows {
            if multi.get(key).is_none() {
                append(key, value)?;
            }
        }
    }
    Ok(query)
}

pub(super) fn target(version: Version, path: &str, event: &Value) -> Result<Uri, Error> {
    if !path.starts_with('/') || path.contains(['\r', '\n']) {
        return Err(Error::InvalidTarget);
    }
    // Never interpret a literal query delimiter in a path as a parameter.
    let mut url = path.replace('?', "%3F").replace('#', "%23");
    let query = match version {
        Version::Rest => rest(event)?,
        Version::Http => match &event["rawQueryString"] {
            Value::Null => String::new(),
            Value::String(raw) => raw.replace('#', "%23"),
            _ => return Err(Error::InvalidTarget),
        },
    };
    if !query.is_empty() {
        if !query.starts_with('?') {
            url.push('?');
        }
        url.push_str(&query);
    }
    url.parse().map_err(|_| Error::InvalidTarget)
}
