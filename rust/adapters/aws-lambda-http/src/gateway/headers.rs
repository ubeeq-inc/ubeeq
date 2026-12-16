use super::{Error, Value, Version};
use http::{HeaderMap, HeaderName, HeaderValue, header};
use serde_json::json;

fn strings(row: &Value, separator: &str) -> Result<String, Error> {
    let items = row.as_array().ok_or(Error::InvalidRequestHeaders)?;
    let parts: Result<Vec<&str>, Error> = items
        .iter()
        .map(|v| v.as_str().ok_or(Error::InvalidRequestHeaders))
        .collect();
    Ok(parts?.join(separator))
}

fn set(map: &mut HeaderMap, key: &str, text: &str) -> Result<(), Error> {
    let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| Error::InvalidRequestHeaders)?;
    let mut value =
        HeaderValue::from_bytes(text.as_bytes()).map_err(|_| Error::InvalidRequestHeaders)?;
    let sensitive = matches!(
        name,
        header::AUTHORIZATION | header::COOKIE | header::PROXY_AUTHORIZATION
    ) || name == "x-api-key";
    if (sensitive || name == header::CONTENT_LENGTH)
        && map.get(&name).is_some_and(|old| old != value)
    {
        return Err(Error::InvalidRequestHeaders);
    }
    value.set_sensitive(sensitive);
    map.try_insert(name, value)
        .map_err(|_| Error::InvalidRequestHeaders)?;
    Ok(())
}

pub(super) fn request(version: Version, event: &Value, length: usize) -> Result<HeaderMap, Error> {
    let mut headers = HeaderMap::new();
    if version == Version::Http && !event["cookies"].is_null() {
        set(&mut headers, "cookie", &strings(&event["cookies"], "; ")?)?;
    }
    for field in ["multiValueHeaders", "headers"] {
        if !event[field].is_null() {
            let values = event[field]
                .as_object()
                .ok_or(Error::InvalidRequestHeaders)?;
            for (name, value) in values {
                if field == "multiValueHeaders" {
                    if value.as_array().is_some_and(|v| v.len() > 1)
                        && [
                            "authorization",
                            "proxy-authorization",
                            "content-length",
                            "x-api-key",
                        ]
                        .iter()
                        .any(|key| key.eq_ignore_ascii_case(name))
                    {
                        return Err(Error::InvalidRequestHeaders);
                    }
                    set(&mut headers, name, &strings(value, ", ")?)?;
                } else {
                    set(
                        &mut headers,
                        name,
                        value.as_str().ok_or(Error::InvalidRequestHeaders)?,
                    )?;
                }
            }
        }
    }
    if let Some(value) = headers.get(header::CONTENT_LENGTH) {
        let bytes = value.as_bytes();
        if !bytes.iter().all(u8::is_ascii_digit)
            || value.to_str().ok().and_then(|s| s.parse::<usize>().ok()) != Some(length)
        {
            return Err(Error::InvalidRequestHeaders);
        }
    } else {
        set(&mut headers, "content-length", &length.to_string())?;
    }
    if headers
        .get("x-request-id")
        .is_none_or(HeaderValue::is_empty)
        && let Some(id) = super::nonempty(&event["requestContext"]["requestId"])
    {
        set(&mut headers, "x-request-id", id)?;
    }
    Ok(headers)
}

pub(super) fn reply(
    version: Version,
    headers: &HeaderMap,
    result: &mut Value,
) -> Result<(), Error> {
    let mut flat = json!({});
    let mut multi = json!({});
    for name in headers.keys() {
        let values = headers
            .get_all(name)
            .iter()
            .map(|v| std::str::from_utf8(v.as_bytes()).map_err(|_| Error::InvalidResponseHeaders))
            .collect::<Result<Vec<_>, _>>()?;
        if values.len() == 1 {
            flat[name.as_str()] = Value::from(values[0]);
            continue;
        }
        if *name != header::SET_COOKIE {
            flat[name.as_str()] = Value::String(values.join(", "));
        } else if version == Version::Http {
            result["cookies"] = json!(values);
        }
        if version == Version::Rest {
            multi[name.as_str()] = json!(values);
        }
    }
    result["headers"] = flat;
    if multi.as_object().is_some_and(|m| !m.is_empty()) {
        result["multiValueHeaders"] = multi;
    }
    Ok(())
}
