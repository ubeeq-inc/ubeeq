//! Only reconstruct public playback links. A publishing host must not
//! pass signing material or substitute a private delivery URL here.
use super::{Error, Value, encode, text};

fn video(library: &str, id: &str) -> Result<String, Error> {
    if !(1..=12).contains(&library.len())
        || library.starts_with('0')
        || !library.bytes().all(|b| b.is_ascii_digit())
        || id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(Error::InvalidLink);
    }
    Ok(format!(
        "https://player.mediadelivery.net/play/{library}/{id}"
    ))
}

fn file(host: &str, path: &str) -> Result<String, Error> {
    let zone = host.strip_suffix(".b-cdn.net").ok_or(Error::InvalidLink)?;
    if zone.is_empty()
        || zone.starts_with('-')
        || !zone
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || path.encode_utf16().count() > 1024
        || path
            .bytes()
            .any(|b| b.is_ascii_control() || b"\\%?#".contains(&b))
    {
        return Err(Error::InvalidLink);
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    let segments = path
        .split('/')
        .map(|s| {
            if matches!(s, "" | "." | "..") {
                Err(Error::InvalidLink)
            } else {
                Ok(encode(s))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("https://{host}/{}", segments.join("/")))
}

/// Supply a connection previously authorized for this Creator. Missing
/// configuration is a host error. An unbound origin or disconnected
/// account simply cannot supply a link.
pub fn playback(
    creator: &str,
    origin: &Value,
    connection: Option<&Value>,
) -> Result<Option<String>, Error> {
    if origin["platform"] != "bunny" {
        return Ok(None);
    }
    let (Some(id), Some(remote)) = (
        text(&origin["integrationAccountId"]),
        text(&origin["remoteId"]),
    ) else {
        return Ok(None);
    };
    let Some(connection) = connection else {
        return Ok(None);
    };
    if creator.is_empty() || connection["id"] != id || connection["creatorId"] != creator {
        return Err(Error::WrongBinding);
    }
    if connection["state"] != "connected"
        || !matches!(
            connection.get("signedPlayback"),
            None | Some(Value::Bool(false))
        )
    {
        return Ok(None);
    }
    match text(&connection["service"]) {
        Some("stream") => video(
            text(&connection["resource"]).ok_or(Error::InvalidLink)?,
            remote,
        )
        .map(Some),
        Some("storage") => text(&connection["cdnHostname"])
            .map(|host| file(host, remote))
            .transpose(),
        _ => Err(Error::InvalidLink),
    }
}
