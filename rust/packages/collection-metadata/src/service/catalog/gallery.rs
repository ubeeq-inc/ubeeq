//! DeviantArt gallery presentation. Public gallery numbers and API
//! folder identifiers are independent. A cover observation can be missing,
//! present or unknown. Only an explicit clear establishes absence.
use super::*;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');
fn number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}
fn public_number(user: &str, remote: &str, raw: &str) -> Option<String> {
    if raw.encode_utf16().count() > 1000 {
        return None;
    }
    let parsed = Url::parse(ubeeq_profile_content::trim(raw)).ok()?;
    if !matches!(parsed.scheme(), "https" | "http")
        || !matches!(
            parsed.host_str(),
            Some("deviantart.com" | "www.deviantart.com")
        )
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return None;
    }
    let parts: Vec<_> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    if !(3..=4).contains(&parts.len())
        || parts[1] != "gallery"
        || !number(parts[2])
        || number(remote) && parts[2] != remote
        || percent_decode_str(parts[0])
            .decode_utf8()
            .ok()?
            .to_lowercase()
            != user.to_lowercase()
    {
        return None;
    }
    Some(parts[2].into())
}
pub fn url(user: &str, remote: &str, observed: Option<&str>) -> Option<String> {
    if matches!(user, "" | "." | "..") {
        return None;
    }
    let id = observed
        .and_then(|raw| public_number(user, remote, raw))
        .or_else(|| number(remote).then(|| remote.to_owned()));
    let base = format!(
        "https://www.deviantart.com/{}/gallery",
        utf8_percent_encode(user, COMPONENT)
    );
    Some(match id {
        Some(v) => format!("{base}/{v}"),
        None => base,
    })
}

fn thumbnail(raw: &Value) -> Option<&str> {
    let thumb = &raw["thumb"];
    let candidates = thumb["thumbs"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&thumb["preview"]]);
    candidates.filter_map(|v| v["src"].as_str()).find(|src| {
        Url::parse(src).is_ok_and(|url| {
            url.scheme() == "https"
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
    })
}
fn known_cover(raw: &Value) -> Option<Option<&str>> {
    for key in ["cover_deviationid", "cover_deviation", "thumb"] {
        let Some(v) = raw.get(key) else { continue };
        if v.is_null() || v == "" {
            return Some(None);
        }
        if let Some(id) = v.as_str().or_else(|| v["deviationid"].as_str()) {
            return Some((!id.is_empty()).then_some(id));
        }
    }
    None
}

fn retained_cover<'a>(
    gallery: &'a Value,
    job: &'a Value,
) -> Option<(&'a str, &'a str, Option<&'a str>)> {
    let saved = &gallery["coverNativeSource"];
    if !saved.is_null() {
        return Some((
            saved["collectionId"].as_str()?,
            saved["sourceKey"].as_str()?,
            saved["updatedAt"].as_str(),
        ));
    }
    let payload = &job["payload"];
    if payload["coverApplied"] != true || payload["useCollectionCover"] != true {
        return None;
    }
    Some((
        payload["collectionId"].as_str()?,
        payload["sourceKey"].as_str()?,
        payload["nativeCoverUpdatedAt"].as_str(),
    ))
}

/// Only compare the exact source image applied to this gallery. A pending
/// job takes precedence over a possibly stale remote absence observation.
pub fn cover(c: &Value, gallery: &Value, job: &Value, raw: &Value) -> Value {
    let image = &c["coverImage"];
    let known = known_cover(raw);
    let remote = known.flatten();
    let status = if image.is_null() {
        "no_native"
    } else if gallery.is_null() {
        "unavailable"
    } else if !job.is_null()
        && !is(
            &job["status"],
            &[
                "successful",
                "failed",
                "cancelled",
                "authentication_required",
            ],
        )
    {
        "queued"
    } else if known == Some(None) {
        "missing"
    } else if let Some((cid, source, updated)) = retained_cover(gallery, job)
        && c["collectionId"] == cid
    {
        if image["renditionKeys"]["desktop"] == source
            && updated
                .filter(|s| !s.is_empty())
                .is_none_or(|at| image["updatedAt"] == at)
            && remote.is_none_or(|id| {
                gallery["coverDeviationId"]
                    .as_str()
                    .is_some_and(|s| id.eq_ignore_ascii_case(s))
            })
        {
            "matching"
        } else {
            "changed"
        }
    } else {
        "unknown"
    };
    let remote_status = match known {
        Some(Some(_)) => "present",
        Some(None) => "missing",
        None if raw["thumb"].is_object() => "present",
        None => "unavailable",
    };
    let format = match image["format"].as_str() {
        Some("profile") => "collection_1x",
        Some(v) => v,
        None => "collection_2x",
    };
    let mut out = json!({"collectionId":c["collectionId"],"format":format,"status":status,"remoteStatus":remote_status});
    set_optional(
        &mut out,
        "galleryInventoryId",
        gallery["externalCollectionId"].as_str(),
    );
    set_optional(
        &mut out,
        "nativeCoverUpdatedAt",
        image["updatedAt"].as_str(),
    );
    set_optional(&mut out, "url", thumbnail(raw));
    set_optional(&mut out, "deviationId", remote);
    out
}
