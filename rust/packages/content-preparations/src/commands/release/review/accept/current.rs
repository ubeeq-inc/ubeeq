//! Resolve only the IDs frozen in the review. The values checked here are
//! current host records, never the representations supplied over HTTP.
use super::super::{eligibility, offer, trigger, works};
use super::{
    Authority, Context, Error, Failure, Result, Studio, Value, bound_target, error, fingerprint,
    identifier, issue, json, list, stale, text, unavailable, wrong_home,
};
use crate::commands::{Record, representations, scoped};
use std::collections::HashSet;

fn changed(message: &'static str) -> Failure {
    issue("review_stale", message)
}

pub(super) fn bindings(
    view: &impl Studio,
    draft: &Value,
    release: &Value,
    ctx: &Context<'_>,
) -> Result<()> {
    let stale_binding = || {
        changed(
            "An announcement account or target changed after review. Review its exact destination again.",
        )
    };
    let trigger = &release["announcementTrigger"];
    let announce = &draft["settings"]["announce"];
    // Derive the complete binding again from the fingerprinted draft. Checking only
    // the surviving destinations would miss a stripped or disabled trigger.
    let mut expected = trigger::draft(announce, ctx.destinations).map_err(|_| stale_binding())?;
    if release["purpose"] != "announcement_draft" {
        if announce["mode"] == "off" {
            expected["behaviour"] = json!("off");
        } else if announce["mode"] == "after_publication" {
            expected["behaviour"] = json!("automatic");
        }
    }
    if *trigger != expected {
        return Err(stale_binding());
    }
    if trigger["behaviour"] == "off" {
        return Ok(());
    }
    if !matches!(trigger["behaviour"].as_str(), Some("draft" | "automatic")) {
        return Err(stale_binding());
    }
    for step in [Some(trigger), trigger.get("followUp")]
        .into_iter()
        .flatten()
    {
        let selected = list(&step["destinations"])?;
        let mut seen = HashSet::new();
        if selected.is_empty() {
            return Err(stale_binding());
        }
        for entry in selected {
            let id = text(&entry["settings"]["destinationId"])?;
            let binding = &entry["binding"];
            let tuple = [
                "provider",
                "accountId",
                "connectionId",
                "targetId",
                "postType",
            ]
            .map(|field| text(&binding[field]))
            .into_iter()
            .collect::<crate::Result<Vec<_>>>()?;
            let key = json!(tuple).to_string();
            let mut found = ctx
                .destinations
                .iter()
                .filter(|d| d["communityDestinationId"] == id);
            let option = found.next().ok_or_else(stale_binding)?;
            if !seen.insert(id)
                || found.next().is_some()
                || wrong_home(view, option)
                || wrong_home(view, binding)
                || option["available"] != true
                || option["destinationKey"] != key
                || option["binding"] != *binding
            {
                return Err(stale_binding());
            }
        }
    }
    Ok(())
}

fn sources(view: &impl Studio, host: &impl Authority, release: &Value) -> Result<()> {
    let changed_media = || changed("Selected announcement media changed. Prepare a fresh review.");
    if let Some(rows) = release.get("announcementMediaSources") {
        for (key, digest) in rows.as_object().ok_or_else(unavailable)? {
            let current = if let Some(id) = key.strip_prefix("work:") {
                let work = view.read(Record::Work, identifier(id)?)?;
                if let Some(work) = work
                    && representations::active(view, &work, id)
                    && !wrong_home(view, &work)
                    && host.publish_allowed(&work)?
                {
                    work
                } else {
                    return Err(issue(
                        "content_held",
                        "An announcement source Work is unavailable.",
                    ));
                }
            } else if let Some(id) = key.strip_prefix("collection:") {
                let row = view
                    .read(Record::Collection, identifier(id)?)?
                    .ok_or_else(changed_media)?;
                if row["collectionId"] != id || wrong_home(view, &row) || !scoped(view, &row) {
                    return Err(changed_media());
                }
                row.get("coverImage")
                    .filter(|v| !v.is_null())
                    .or_else(|| row.get("coverAssetId"))
                    .ok_or_else(changed_media)?
                    .clone()
            } else {
                let asset = view.asset(key)?.ok_or_else(changed_media)?;
                if asset["assetId"] != *key || !scoped(view, &asset) || wrong_home(view, &asset) {
                    return Err(changed_media());
                }
                asset
            };
            if digest != &fingerprint(&current) {
                return Err(changed_media());
            }
        }
    }
    let files = list(&release["announcementMediaFiles"])?;
    if files.iter().any(|file| wrong_home(view, file)) {
        return Err(unavailable());
    }
    host.guard_media(text(&release["id"])?, files)
}

pub(super) fn outputs(
    view: &impl Studio,
    draft: &Value,
    release: &Value,
    selection: eligibility::Selection,
) -> Result<()> {
    let public = list(&release["outputs"])?;
    let private = list(&release["fullOutputs"])?;
    if (selection.full && private.len() != public.len()) || (!selection.full && !private.is_empty())
    {
        return Err(stale());
    }
    let units = list(&draft["units"])?;
    let kind = if selection.preview { "preview" } else { "full" };
    let mut rows = public.iter().peekable();
    for subject in units.iter().filter(|s| s["kind"] == "work") {
        if !draft["releaseScope"].is_null()
            && !list(&draft["releaseScope"]["workIds"])?.contains(&subject["id"])
            && rows.peek().is_none_or(|row| row["subject"] != *subject)
        {
            continue;
        }
        let output = rows.next().ok_or_else(stale)?;
        if output["kind"] != kind || output["subject"] != *subject {
            return Err(stale());
        }
    }
    if rows.next().is_some() {
        return Err(stale());
    }
    for (full, output) in private.iter().zip(public) {
        if full["kind"] != "full" || full["subject"] != output["subject"] {
            return Err(stale());
        }
    }
    let mut seen = HashSet::new();
    for rows in [public, private] {
        seen.clear();
        for output in rows {
            let subject = &output["subject"];
            if !matches!(output["kind"].as_str(), Some("preview" | "full"))
                || wrong_home(view, output)
                || subject["kind"] != "work"
                || !seen.insert(text(&subject["id"])?)
                || !units.contains(subject)
            {
                return Err(stale());
            }
            representations::verified(output, text(&output["id"])?)?;
        }
    }
    Ok(())
}

pub(super) fn verify(
    view: &impl Studio,
    host: &impl Authority,
    ctx: &Context<'_>,
    draft: &Value,
    release: &Value,
    at: &str,
) -> Result<()> {
    let creator = view.scope().creator;
    if wrong_home(view, ctx.creator)
        || (ctx.creator["creatorId"] != creator && ctx.creator["id"] != creator)
        || ctx.creator.get("id").is_some_and(|v| v != creator)
    {
        return Err(Error::AccessDenied.into());
    }
    if release["creatorFingerprint"] != fingerprint(ctx.creator)
        || ctx.rules_revision.is_null()
        || release["blockRulesRevision"] != *ctx.rules_revision
    {
        return Err(changed(
            "Creator settings or announcement rules changed since review.",
        ));
    }
    if ctx.activation != (release["announcementActivationProtocol"] == 1)
        || release
            .get("announcementActivationProtocol")
            .is_some_and(|v| v != 1)
        || release
            .get("connected")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        || !list(&release["completed"])?.is_empty()
        || release.get("announcementActivation").is_some()
        || release.get("operationId").is_some()
    {
        return Err(unavailable());
    }
    let draft_only = release["purpose"] == "announcement_draft";
    if draft_only {
        if draft["review"]["action"] != "save"
            || !list(&release["outputs"])?.is_empty()
            || release.get("offerFingerprint").is_some()
            || !release["announcementDraftContent"].is_object()
        {
            return Err(stale());
        }
    } else if release.get("purpose").is_some()
        || !matches!(
            draft["review"]["action"].as_str(),
            Some("publish" | "schedule")
        )
        || release["hierarchyFingerprint"]
            .as_str()
            .is_none_or(str::is_empty)
        || release.get("scheduledAt") != draft["settings"]["releaseTime"].get("instant")
    {
        return Err(stale());
    }
    let hashes = release["publicationFingerprints"]
        .as_object()
        .ok_or_else(unavailable)?;
    for (id, hash) in hashes {
        let rows = works::native(view, host, identifier(id)?)?;
        if hash != &fingerprint(&json!(rows)) {
            return Err(changed("A selected Publication changed after review."));
        }
    }
    if !draft_only {
        eligibility::ready(draft)?;
        let selection =
            eligibility::select(host, draft, text(&draft["review"]["action"])?, at, true)?;
        outputs(view, draft, release, selection)?;
        let current = offer::capture(view, host, draft)?;
        if release.get("offerFingerprint") != current.as_ref().map(|v| json!(v)).as_ref() {
            return Err(changed(
                "The reviewed premium offering changed. Review its current access before publishing.",
            ));
        }
    }
    sources(view, host, release)?;
    let trigger = &release["announcementTrigger"];
    bindings(view, draft, release, ctx)?;
    host.validate_trigger(trigger)?;
    let units = list(&draft["units"])?;
    let manager = units.iter().any(|r| r["kind"] == "collection");
    let actor = text(&release["actorId"])?;
    if actor != view.actor() && !view.release_actor_allowed(actor, manager)? {
        return Err(Error::AccessDenied.into());
    }
    for unit in units {
        let target = bound_target(view, unit)?;
        if wrong_home(view, &target) {
            return Err(Error::AccessDenied.into());
        }
        if unit["kind"] == "work" && !draft_only {
            if !hashes.contains_key(text(&unit["id"])?) {
                return Err(stale());
            }
            if !host.publish_allowed(&target)? {
                return Err(error(
                    423,
                    "content_held",
                    "A selected Work has an active publication hold.",
                ));
            }
        }
    }
    Ok(())
}
