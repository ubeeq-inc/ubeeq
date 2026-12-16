//! Advance native collection and Volume releases. A single call returns at
//! most one transaction. No provider call or background work is performed.
use super::super::{offer, works};
use super::{
    Context, Error, Result, Studio, Value, bound_target, fingerprint, identifier, json, list,
    revision, stale, text, unavailable, work, wrong_home,
};
use crate::{Record, next_revision, scoped};
use std::collections::HashSet;
mod graph;
use graph::Graph;

const EXCLUDED: &str = "Required gallery results are unavailable.";
const PREVIEW: &str = "An updated preview needs its reviewed Publication before gallery placement.";

/// Supply the current host destination, durable progress and per-member
/// eligibility from the same guarded snapshot as the Work driver.
pub trait Execution {
    fn collection_destination(&self) -> Result<&str>;
    /// Read the private checkpoint for this exact release in the current
    /// tenant, Creator and cell. Guard absence along with all positive reads.
    fn collection_checkpoint(&self, release_id: &str) -> Result<Option<String>>;
    /// Evaluate the current policy and rights for a live member, including
    /// Works released earlier. Missing evidence is an error.
    fn member_allowed(&self, work: &Value, publication: &Value) -> Result<bool>;
}

/// Commit all fields together. Replace membership only for a preview.
/// The private checkpoint is separate from the public release representation.
#[derive(Debug)]
#[must_use]
pub struct Publish {
    pub collection: Value,
    pub organization: Value,
    pub preview: Option<Vec<Value>>,
    pub draft: Value,
    pub release: Value,
    pub checkpoint: String,
}

#[derive(Debug)]
#[must_use]
pub enum Step {
    /// A Work transaction, review, idle decision or final completion.
    Work(work::Step),
    /// Publish exactly one gallery and retain the resulting checkpoint.
    Publish(Box<Publish>),
}

/// Classify a release before routing it. Only [plan] can authorize a change.
pub fn supports(draft: &Value, release: &Value) -> bool {
    let access = &draft["settings"]["access"];
    work::native_only(draft, release)
        && ((access == "free" && release.get("offerFingerprint").is_none())
            || (access == "premium" && release["offerFingerprint"].is_string()))
        && draft["units"].as_array().is_some_and(|units| {
            units.iter().any(|u| u["kind"] == "collection")
                && units
                    .iter()
                    .all(|u| matches!(u["kind"].as_str(), Some("work" | "collection")))
        })
}

/// Execute as the saved actor with current management permission. After
/// contention or a lost reply, reload all evidence before calling again.
pub fn plan(
    view: &impl Studio,
    id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &(impl work::Execution + Execution),
) -> Result<Step> {
    work::advance(view, id, at, ctx, host, Some(host))
}

fn completed(release: &Value) -> Result<&[Value]> {
    Ok(release
        .get("collectionsCompleted")
        .map(list)
        .transpose()?
        .unwrap_or_default())
}

// The reference transaction advances the unit and entry target, leaving
// the signed review and hierarchy references intact. Only rewind the exact
// ordered prefix before checking the original admission fingerprint.
pub(super) fn restore_revisions(draft: &mut Value, release: &Value) -> Result<()> {
    let done = completed(release)?;
    if done.is_empty() {
        return if release.get("collectionsCompleted").is_some() {
            Err(stale())
        } else {
            Ok(())
        };
    }
    let units = draft["units"].as_array_mut().ok_or_else(stale)?;
    let mut refs = units.iter_mut().filter(|r| r["kind"] == "collection");
    for id in done {
        let unit = refs.next().filter(|r| r["id"] == *id).ok_or_else(stale)?;
        let before = revision(&unit["revision"])?
            .checked_sub(1)
            .ok_or_else(stale)?;
        unit["revision"] = json!(before);
    }
    let target = &draft["entry"]["target"];
    if target["kind"] == "collection" && done.contains(&target["id"]) {
        let before = revision(&target["revision"])?
            .checked_sub(1)
            .ok_or_else(stale)?;
        draft["entry"]["target"]["revision"] = json!(before);
    }
    Ok(())
}

fn galleries(draft: &Value) -> Result<Vec<&Value>> {
    let mut ids = HashSet::new();
    let mut refs = vec![];
    for unit in list(&draft["units"])? {
        if !ids.insert(identifier(text(&unit["id"])?)?) {
            return Err(stale());
        }
        if unit["kind"] == "collection" {
            refs.push(unit);
        }
    }
    Ok(refs)
}

pub(super) struct Checked<'a> {
    graph: Graph,
    driver: &'a dyn Execution,
    destination: &'a str,
    state: Value,
}

pub(super) fn verify<'a>(
    view: &impl Studio,
    host: &impl work::Execution,
    driver: &'a dyn Execution,
    draft: &Value,
    release: &Value,
) -> Result<Checked<'a>> {
    let graph = Graph::load(view, host, draft)?;
    for unit in galleries(draft)? {
        let id = text(&unit["id"])?;
        graph.resolve(id)?;
        if let Some(rows) = preview_rows(draft, id, text(&release["createdAt"])?)? {
            let outputs = list(&release["outputs"])?;
            if rows.iter().any(|m| {
                !outputs.iter().any(|o| {
                    o["kind"] == "preview"
                        && o["id"] == m["representationId"]
                        && o["subject"]["id"] == m["workId"]
                })
            }) {
                return Err(stale());
            }
        }
    }
    if release.get("offerFingerprint")
        != offer::capture(view, host, draft)?
            .map(Value::String)
            .as_ref()
    {
        return Err(stale());
    }
    let stored = driver.collection_checkpoint(text(&release["id"])?)?;
    let destination = text_field(driver.collection_destination()?)?;
    let state = view.organization()?;
    if wrong_home(view, &state) {
        return Err(Error::AccessDenied.into());
    }
    if completed(release)?.is_empty() {
        if stored.is_some() {
            return Err(stale());
        }
    } else {
        let expected = graph.checkpoint(view, draft, release, &state, destination)?;
        if stored.as_ref() != Some(&expected) {
            return Err(stale());
        }
    }
    Ok(Checked {
        graph,
        driver,
        destination,
        state,
    })
}

fn text_field(value: &str) -> Result<&str> {
    if value.is_empty() || value.trim() != value {
        Err(unavailable())
    } else {
        Ok(value)
    }
}

fn preview_rows(draft: &Value, id: &str, now: &str) -> Result<Option<Vec<Value>>> {
    let previews = list(&draft["previews"])?;
    let mut gallery = None;
    for p in previews {
        if let Some(key) = p.get("previewCollectionId") {
            let key = identifier(text(key)?)?;
            if gallery.replace(key).is_some_and(|prior| prior != key) {
                return Err(stale());
            }
        }
    }
    if gallery != Some(id) {
        return Ok(None);
    }
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for p in previews {
        if let Some(ids) = p.get("representationIds") {
            let work = identifier(text(&p["target"]["id"])?)?;
            for rep in list(ids)? {
                if !seen.insert(work) || p["target"]["kind"] != "work" {
                    return Err(stale());
                }
                rows.push(
                    json!({"tenantId":draft["tenantId"],"collectionId":id,"workId":work,
                    "representationId":text(rep)?,"position":rows.len(),"addedAt":now}),
                );
            }
        }
    }
    Ok(Some(rows))
}

fn member(
    view: &impl Studio,
    host: &impl work::Execution,
    checked: &Checked<'_>,
    id: &str,
    preview: Option<&Value>,
) -> Result<Option<&'static str>> {
    let Some(row) = view.read(Record::Work, id)? else {
        return Ok(Some(EXCLUDED));
    };
    if !scoped(view, &row) || wrong_home(view, &row) || row["workId"] != id {
        return Err(Error::AccessDenied.into());
    }
    let native = works::native(view, host, id)?;
    let [publication] = native.as_slice() else {
        return Ok(Some(if preview.is_some() { PREVIEW } else { EXCLUDED }));
    };
    if let Some(m) = preview {
        let manifest = &publication["providerData"]["contentRepresentation"]["manifest"];
        if manifest["schemaVersion"] != 1 || m["representationId"] != manifest["id"] {
            return Ok(Some(PREVIEW));
        }
    }
    let destination = &publication["providerData"]["nativeDestination"];
    if !scoped(view, publication)
        || publication["workId"] != id
        || matches!(row["status"].as_str(), Some("deleted" | "archived"))
        || !row["deletedAt"].is_null()
        || !row["archivedAt"].is_null()
        || publication["status"] != "live"
        || !matches!(
            publication["visibility"].as_str(),
            Some("public" | "unlisted")
        )
        || (!destination.is_null() && destination != checked.destination)
        || !host.publish_allowed(&row)?
        || !checked.driver.member_allowed(&row, publication)?
    {
        return Ok(Some(EXCLUDED));
    }
    Ok(None)
}

pub(super) fn publish(
    view: &impl Studio,
    host: &impl work::Execution,
    checked: Checked<'_>,
    mut draft: Value,
    mut release: Value,
    at: &str,
) -> Result<Step> {
    let refs = galleries(&draft)?;
    let done = completed(&release)?;
    // Earlier galleries must still be safe on the final invocation.
    for id in done {
        for work_id in checked.graph.resolve(text(id)?)? {
            if let Some(reason) = member(view, host, &checked, &work_id, None)? {
                return Ok(Step::Work(work::review(release, reason)));
            }
        }
    }
    let Some(unit) = refs.get(done.len()) else {
        return Ok(Step::Work(work::finish(release, draft, at)?));
    };
    let id = text(&unit["id"])?.to_owned();
    let mut collection = bound_target(view, unit)?;
    let preview = preview_rows(&draft, &id, at)?;
    let ids = if let Some(rows) = &preview {
        if collection["type"] == "volume" {
            return Err(unavailable());
        }
        rows.iter()
            .map(|m| text(&m["workId"]).map(str::to_owned))
            .collect::<crate::Result<Vec<_>>>()?
    } else {
        checked.graph.resolve(&id)?
    };
    for (i, key) in ids.iter().enumerate() {
        if let Some(reason) = member(
            view,
            host,
            &checked,
            key,
            preview.as_ref().map(|rows| &rows[i]),
        )? {
            return Ok(Step::Work(work::review(release, reason)));
        }
    }
    let Checked {
        mut graph,
        destination,
        mut state,
        ..
    } = checked;
    let revision = next_revision(&state["revision"])?;
    let publications = state["publications"].as_array_mut().ok_or_else(stale)?;
    let matches = |p: &Value| p["collectionId"] == id && p["destination"] == destination;
    let mut old = publications.iter().filter(|p| matches(p));
    let prior = old.next();
    if old.next().is_some() || prior.is_some_and(|p| wrong_home(view, p)) {
        return Err(stale());
    }
    let version = prior
        .map(|p| next_revision(&p["revision"]))
        .transpose()?
        .unwrap_or(1);
    let mut released = vec![];
    if preview.is_some() {
        released = ids.clone();
    } else {
        let previous = prior
            .and_then(|p| p.get("releasedWorkIds"))
            .map(list)
            .transpose()?
            .unwrap_or_default();
        for key in previous.iter().chain(
            list(&release["outputs"])?
                .iter()
                .map(|o| &o["subject"]["id"]),
        ) {
            let key = text(key)?.to_owned();
            if ids.contains(&key) && !released.contains(&key) {
                released.push(key);
            }
        }
    }
    if ids.len() != released.len() {
        return Ok(Step::Work(work::review(release, EXCLUDED)));
    }
    let settings = &draft["settings"];
    let mut publication = json!({"collectionId":id,"destination":destination,"revision":version,"release":"published",
        "scope":"selected","selectedWorkIds":ids,"releasedWorkIds":released,"includedWorkIds":ids,"excluded":[],
        "updatedAt":at,"publishedAt":prior.and_then(|r|r["publishedAt"].as_str()).unwrap_or(at),
        "audience":if preview.is_some() || settings["access"]=="free" {"public"} else {"premium"}});
    if preview.is_none()
        && let Some(offer) = settings.get("offerId")
    {
        publication["offerId"] = offer.clone();
    }
    publications.retain(|p| !matches(p));
    publications.push(publication);
    state["revision"] = json!(revision);
    let next = json!(next_revision(&unit["revision"])?);
    collection["revision"] = next.clone();
    collection["updatedAt"] = json!(at);
    collection["status"] = json!("published");
    collection["visibility"] = if preview.is_some() || settings["visibility"].is_null() {
        json!("public")
    } else {
        settings["visibility"].clone()
    };
    for r in draft["units"].as_array_mut().ok_or_else(stale)? {
        if r["id"] == id {
            r["revision"] = next.clone();
        }
    }
    if draft["entry"]["target"]["kind"] == "collection" && draft["entry"]["target"]["id"] == id {
        draft["entry"]["target"]["revision"] = next;
    }
    let mut completed = done.to_vec();
    completed.push(json!(id));
    release["collectionsCompleted"] = Value::Array(completed);
    graph.replace(&id, &collection, preview.as_deref())?;
    let checkpoint = graph.checkpoint(view, &draft, &release, &state, destination)?;
    Ok(Step::Publish(Box::new(Publish {
        collection,
        organization: state,
        preview,
        draft,
        release,
        checkpoint,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewind_only_committed_gallery_targets() {
        let mut draft = json!({
            "entry":{"target":{"kind":"collection","id":"first","revision":2}},
            "units":[
                {"kind":"work","id":"one","revision":3},
                {"kind":"collection","id":"first","revision":2},
                {"kind":"collection","id":"second","revision":9}
            ],
            "hierarchy":{"children":[{"kind":"collection","id":"first","revision":1}]}
        });
        for invalid in [
            json!([]),
            json!(["second"]),
            json!(["first", "first"]),
            json!(["first", "second", "third"]),
        ] {
            assert!(
                restore_revisions(&mut draft.clone(), &json!({"collectionsCompleted":invalid}))
                    .is_err()
            );
        }
        restore_revisions(&mut draft, &json!({"collectionsCompleted":["first"]})).unwrap();
        assert_eq!(draft["entry"]["target"]["revision"], 1);
        assert_eq!(draft["units"][0]["revision"], 3);
        assert_eq!(draft["units"][1]["revision"], 1);
        assert_eq!(draft["units"][2]["revision"], 9);
        assert_eq!(draft["hierarchy"]["children"][0]["revision"], 1);
    }
}
