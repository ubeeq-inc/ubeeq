//! Validate the current draft and resolved native destinations before any
//! file materialization. A mixed provider plan may never be silently reduced
//! to a native-only release.
use super::{Evidence, Failure, Result, Value, error, list, text, unavailable};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(super) fn issue(code: &'static str, message: &'static str) -> Failure {
    error(409, code, message)
}

pub(super) fn ready(d: &Value) -> Result<()> {
    if !d["changes"].is_null() && d["changes"]["state"] != "applied" {
        return Err(issue(
            "changes_pending",
            "Review and apply pending contents before reviewing publication.",
        ));
    }
    if list(&d["units"])?.is_empty() {
        return Err(issue(
            "content_pending",
            "Save the private content unit before publication review.",
        ));
    }
    if list(&d["objects"])?.iter().any(|o| {
        matches!(
            o["role"].as_str(),
            Some("original" | "cover" | "attachment")
        ) && o["result"].is_null()
    }) {
        return Err(issue(
            "content_pending",
            "Save the newly added content before reviewing its publication.",
        ));
    }
    Ok(())
}

pub(super) struct Selection {
    pub preview: bool,
    pub full: bool,
}

pub(super) fn select(
    host: &impl Evidence,
    d: &Value,
    action: &str,
    at: &str,
    targets: bool,
) -> Result<Selection> {
    let s = &d["settings"];
    let destinations = list(&s["publishDestinations"])?;
    let announce = &s["announce"];
    if announce["mode"] == "after_publication"
        && !destinations.iter().any(|dest| dest["required"] == true)
    {
        return Err(issue(
            "destination_required",
            "Choose at least one required content result before announcing after publication.",
        ));
    }
    if destinations.is_empty() {
        return Err(issue(
            "destination_required",
            "Choose a content publication destination.",
        ));
    }
    if action == "schedule" && destinations.iter().any(|d| d["destination"] == "website") {
        return Err(issue(
            "unsupported_operation",
            "This website publisher supports reviewed publication now. Publish the website now, or schedule the other destinations separately; the saved website preparation is retained.",
        ));
    }
    let mut connected = false;
    let mut selection = Selection {
        preview: false,
        full: false,
    };
    for dest in destinations {
        if !host.is_native(text(&dest["destination"])?) {
            connected = true;
            continue;
        }
        if !dest["connectionId"].is_null()
            || !dest["targetId"].is_null()
            || dest["representation"] == "link"
        {
            return Err(issue(
                "unsupported_operation",
                "Choose a full or preview native content representation.",
            ));
        }
        selection.preview |= dest["representation"] == "preview";
        selection.full |= dest["representation"] == "full";
    }
    if connected && !host.connected_runtime() {
        return Err(issue(
            "unsupported_operation",
            "The connected publishing runtime is unavailable on this instance.",
        ));
    }
    match s["access"].as_str() {
        Some("members") => {
            return Err(issue(
                "access_unresolved",
                "Bind the existing membership entitlement from content management before releasing member content. Follower access cannot substitute for membership.",
            ));
        }
        Some("free" | "premium") => (),
        _ => {
            return Err(issue(
                "access_unresolved",
                "Choose Free / public for this release, or finish the existing premium/member offering setup from content management. Protected originals will remain private.",
            ));
        }
    }
    if s["discovery"] == true && s["visibility"] == "unlisted" {
        return Err(issue(
            "discovery_requires_public",
            "Discovery requires a public native Work. Choose public visibility or turn Discovery off.",
        ));
    }
    if s["releaseTime"].is_null() {
        if action == "schedule" {
            return Err(issue(
                "time_required",
                "Resolve a release date, local time and IANA zone before scheduling.",
            ));
        }
    } else {
        let instant = OffsetDateTime::parse(text(&s["releaseTime"]["instant"])?, &Rfc3339)
            .map_err(|_| unavailable())?;
        let now = OffsetDateTime::parse(at, &Rfc3339).map_err(|_| unavailable())?;
        if instant <= now {
            return Err(issue(
                "time_elapsed",
                "The chosen release time has passed. Review a new time.",
            ));
        }
        host.validate_release_time(&s["releaseTime"])?;
    }
    if s["access"] == "premium" {
        if !list(&d["previews"])?
            .iter()
            .any(|p| p["previewCollectionId"].is_string())
        {
            return Err(issue(
                "preview_missing",
                "Prepare the linked Preview Gallery before reviewing the premium release.",
            ));
        }
        if !list(&d["units"])?.iter().any(|r| r["kind"] == "collection") {
            return Err(issue(
                "access_unresolved",
                "Individual premium/member access remains available through Work management. Bind that existing offering before releasing full content.",
            ));
        }
        // Review only the approved preview. Preserve the protected full
        // output in the private record regardless of the native selection.
        selection.preview = true;
        selection.full = true;
    }
    if announce["mode"] == "after_publication" && list(&announce["destinationIds"])?.is_empty() {
        return Err(issue(
            "destination_required",
            "Choose announcement destinations, or prepare an unsent draft.",
        ));
    }
    let primary = !list(&announce["destinationIds"])?.is_empty();
    let follow = announce["followUp"]
        .get("destinationIds")
        .and_then(Value::as_array)
        .is_some_and(|v| !v.is_empty());
    if connected || (announce["mode"] != "off" && (primary || follow) && (!targets || !primary)) {
        return Err(unavailable());
    }
    Ok(selection)
}
