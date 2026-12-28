//! Private announcement authoring. Reviews can capture immutable media
//! receipts. Direct drafts have no media side effects, no dispatch and no
//! approval authority. The host owns its template renderer and document,
//! policy, destination and provider adapters.
use super::{
    Edit, Error, Failure, Record, Result, Value, access, bound_target, conflict, error,
    fingerprint, get_current, http::Studio, identifier, json, list, review_save, revision, scoped,
    text,
};
use std::collections::HashSet;
pub(super) mod preview;
pub(super) mod trigger;

struct Document<'a> {
    primary: Option<Value>,
    selected: Vec<&'a Value>,
    content: Value,
}

pub struct Request {
    draft: Value,
    subject: Value,
    target: Value,
    works: Vec<String>,
    versions: Vec<String>,
    actor: String,
    at: String,
    reviewed: Option<Value>,
}

/// Supply facts from the same authorized snapshot as the current draft.
/// A missing known link means an authoritative lookup returned no link.
/// Missing configuration or a failed lookup must produce an error.
pub struct Context<'a> {
    pub creator: &'a Value,
    pub primary: Option<&'a Value>,
    pub origin: Option<&'a str>,
    pub destinations: &'a [Value],
    pub rules_revision: &'a Value,
    pub activation: bool,
    pub draft_provider: &'a str,
}

pub struct Staged {
    pub blocks: Vec<Value>,
    pub files: Vec<Value>,
}

/// Keep document normalization in the host that owns the authoring schema.
/// Validate the rules and bindings before allowing a review to be stored.
pub trait Documents {
    fn render(&self, input: &Value) -> Result<Vec<Value>>;
    fn parse(&self, document: &Value, works: &[String]) -> Result<Value>;
    fn validate(&self, content: &Value, selected: &[&Value], rules_revision: &Value) -> Result<()>;
    fn for_destination(&self, document: &Value, destination: &str) -> Result<Value>;
    fn validate_trigger(&self, trigger: &Value) -> Result<()>;
}

#[must_use]
pub enum Change {
    /// Compare the draft revision and the entire read set, put the draft
    /// and immutable release atomically, then return only the response.
    Review {
        draft: Value,
        release: Value,
        response: Value,
    },
    /// Claim both the announcement ID and its idempotency key atomically.
    /// Persist the host projection in the same commit. Never dispatch.
    Create { publication: Value },
    /// The host must still prove current authority before replying.
    Existing { publication: Value },
}

fn changed(message: &'static str) -> Failure {
    error(409, "revision_conflict", message)
}
fn unavailable() -> Failure {
    Error::Unavailable.into()
}
pub(super) fn wrong_home(view: &impl Studio, v: &Value) -> bool {
    v.get("tenantId").is_some_and(|t| t != view.scope().tenant)
        || v.get("creatorId")
            .is_some_and(|c| c != view.scope().creator)
        || v.get("creatorIdentityId")
            .is_some_and(|id| id != view.scope().creator)
        || v.get("cellId").is_some_and(|c| c != view.scope().cell)
        || v.get("homeCellId").is_some_and(|c| c != view.scope().cell)
}

pub(super) fn begin(
    view: &impl Studio,
    edit: Edit<'_>,
    review: Option<&str>,
    at: &str,
) -> Result<Request> {
    select(view, edit, review, at, None)
}

pub(super) fn for_release(view: &impl Studio, reviewed: &Value, at: &str) -> Result<Request> {
    let draft = &reviewed["draft"];
    let edit = Edit {
        id: text(&draft["id"])?,
        expected_revision: revision(&draft["revision"])?,
    };
    select(
        view,
        edit,
        Some(text(&reviewed["review"]["id"])?),
        at,
        Some(reviewed),
    )
}

fn select(
    view: &impl Studio,
    edit: Edit<'_>,
    review: Option<&str>,
    at: &str,
    prepared: Option<&Value>,
) -> Result<Request> {
    access(view, false)?;
    let draft = get_current(view, edit.id)?;
    if wrong_home(view, &draft) {
        return Err(Error::AccessDenied.into());
    }
    if review.is_some() {
        if draft["state"] != "draft" || revision(&draft["revision"])? != edit.expected_revision {
            return Err(changed("The preparation changed."));
        }
    } else if revision(&draft["revision"])? != edit.expected_revision {
        return Err(changed("The content preparation changed."));
    }
    let units = list(&draft["units"])?;
    let gallery = list(&draft["previews"])?.iter().find_map(|v| {
        v["previewCollectionId"]
            .as_str()
            .filter(|id| !id.is_empty())
    });
    let subject = gallery
        .and_then(|id| units.iter().find(|u| u["id"] == id))
        .or_else(|| units.iter().find(|u| u["kind"] == "collection"))
        .or_else(|| draft["entry"].get("target").filter(|v| !v.is_null()))
        .or_else(|| units.first())
        .ok_or_else(|| {
            error(
                409,
                "content_pending",
                if review.is_some() {
                    "Select or save content before preparing its announcement."
                } else {
                    "Save or select content before preparing its announcement."
                },
            )
        })?
        .clone();
    let target = bound_target(view, &subject)?;
    if wrong_home(view, &target) {
        return Err(Error::AccessDenied.into());
    }
    let announce = &draft["settings"]["announce"];
    if review.is_none() && !announce["media"].is_null() && announce["media"]["mode"] != "none" {
        return Err(error(
            409,
            "review_required",
            "Review the selected announcement media before creating its authoring draft.",
        ));
    }
    let mut works = Vec::new();
    let mut versions = Vec::new();
    for unit in units {
        let current = bound_target(view, unit)?;
        if wrong_home(view, &current) {
            return Err(Error::AccessDenied.into());
        }
        versions.push(fingerprint(&current));
        if unit["kind"] == "work" {
            works.push(text(&unit["id"])?.to_owned());
        }
    }
    let reviewed = if let Some(prepared) = prepared {
        Some(prepared.clone())
    } else {
        review
            .map(|id| review_save(view, edit, id, at).map(|v| v.result))
            .transpose()?
    };
    Ok(Request {
        draft,
        subject,
        target,
        works,
        versions,
        actor: view.actor().to_owned(),
        at: at.to_owned(),
        reviewed,
    })
}

pub(super) fn encode(id: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            encoded.push(char::from(b));
        } else {
            write!(encoded, "%{b:02X}").expect("string write");
        }
    }
    encoded
}

impl Request {
    pub fn subject(&self) -> &Value {
        &self.subject
    }
    pub fn works(&self) -> &[String] {
        &self.works
    }
    pub fn announcement(&self) -> &Value {
        &self.draft["settings"]["announce"]
    }
    pub fn review(&self) -> Option<&Value> {
        self.reviewed.as_ref().map(|v| &v["review"])
    }
    pub fn publication_id(&self) -> Option<String> {
        self.reviewed
            .is_none()
            .then(|| fingerprint(&json!([self.draft["id"], "ad-hoc", "announcement-draft"])))
    }
    fn collection(&self) -> bool {
        self.subject["kind"] == "collection"
    }
    fn source_key(&self) -> &'static str {
        if self.collection() {
            "sourceCollectionId"
        } else {
            "sourceWorkId"
        }
    }
    fn primary(&self, ctx: &Context<'_>) -> Result<Option<Value>> {
        if let Some(link) = ctx.primary {
            text(&link["url"])?;
            return Ok(Some(link.clone()));
        }
        if self.reviewed.is_none() {
            return Ok(None);
        }
        let missing = || {
            error(
                409,
                "link_unavailable",
                "Configure a public content URL before preparing this linked announcement.",
            )
        };
        let base = ctx.origin.filter(|v| !v.is_empty()).ok_or_else(missing)?;
        let creator = encode(
            ctx.creator["slug"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(missing)?,
        );
        let slug = encode(
            self.target["slug"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(missing)?,
        );
        let kind = if self.collection() {
            "collections"
        } else {
            "works"
        };
        let base = base.strip_suffix('/').unwrap_or(base);
        Ok(Some(
            json!({"url":format!("{base}/creators/{creator}/{kind}/{slug}"),"label":"View content"}),
        ))
    }
}

impl Request {
    fn publication(
        &self,
        ctx: &Context<'_>,
        content: &Value,
        primary: Option<&Value>,
    ) -> Result<Value> {
        let id = self.publication_id().ok_or_else(conflict)?;
        identifier(ctx.draft_provider)?;
        let mut payload = json!({"planVersion":1,"revision":1,"title":self.draft["title"],"text":content["text"],
            "document":content["document"],"announcement":content,"format":"recommended",
            "destinationIds":self.announcement()["destinationIds"]});
        payload[self.source_key()] = self.subject["id"].clone();
        if let Some(url) = content["primary"]["url"]
            .as_str()
            .or_else(|| primary.and_then(|p| p["url"].as_str()))
        {
            payload["url"] = json!(url);
        }
        if let Some(overrides) = content.get("destinationDocuments") {
            payload["destinationDocuments"] = overrides.clone();
        }
        Ok(
            json!({"announcementPublicationId":id,"tenantId":self.draft["tenantId"],"userId":self.actor,
            "creatorIdentityId":self.draft["creatorId"],"provider":ctx.draft_provider,"preset":"recommended","origin":"manual",
            "kind":"ad_hoc","subject":{"type":self.subject["kind"],"ids":[self.subject["id"]]},"status":"draft",
            "idempotencyKey":format!("content-draft:{id}"),"payload":payload,"attemptCount":0,"createdAt":self.at,"updatedAt":self.at}),
        )
    }

    fn document_input(
        &self,
        ctx: &Context<'_>,
        host: &impl Documents,
        selected: &[&Value],
        primary: Option<&Value>,
        staged: &Staged,
    ) -> Result<Value> {
        let announce = self.announcement();
        // The built-in template always interpolates the primary URL.
        // Custom templates can be text-only. The renderer checks their
        // actual bindings and applies the durable URL policy.
        if primary.is_none() && announce["template"].is_null() {
            return Err(error(
                409,
                "LINK_NOT_READY",
                "Resolve a durable, credential-free primary content link before preparing this announcement.",
            ));
        }
        let count = self.works.len();
        let mut spec = json!({"template":trigger::template(announce),"values":{
            "collection.title":self.draft["title"],"collection.description":"",
            "creator.name":ctx.creator["name"].as_str().unwrap_or(""),
            "primaryLink.url":primary.and_then(|v|v["url"].as_str()).unwrap_or(""),
            "primaryLink.label":primary.and_then(|v|v["label"].as_str()).unwrap_or("View content"),
            "release.newWorkCount":count
        }});
        let render = |spec: &Value| -> Result<Value> {
            let mut blocks = host.render(spec)?;
            blocks.extend_from_slice(&staged.blocks);
            Ok(json!({"version":1,"blocks":blocks}))
        };
        let mut input =
            json!({"title":self.draft["title"],"format":"recommended","document":render(&spec)?});
        if let Some(link) = primary {
            input["url"] = link["url"].clone();
        }
        input[self.source_key()] = self.subject["id"].clone();
        if self.reviewed.is_some() {
            let mut documents = json!({});
            for option in selected {
                spec["platform"] = option["binding"]["provider"].clone();
                spec["destinationKey"] = option["destinationKey"].clone();
                documents[text(&option["communityDestinationId"])?] = render(&spec)?;
            }
            input["destinationDocuments"] = documents;
        }
        Ok(input)
    }

    fn compose<'a>(
        &self,
        view: &impl Studio,
        ctx: &Context<'a>,
        host: &impl Documents,
        staged: &Staged,
    ) -> Result<Document<'a>> {
        access(view, false)?;
        if view.actor() != self.actor
            || !scoped(view, &self.draft)
            || wrong_home(view, &self.draft)
            || wrong_home(view, ctx.creator)
            || (ctx.creator["creatorId"] != view.scope().creator
                && ctx.creator["id"] != view.scope().creator)
            || ctx
                .creator
                .get("id")
                .is_some_and(|v| v != view.scope().creator)
        {
            return Err(Error::AccessDenied.into());
        }
        if get_current(view, text(&self.draft["id"])?)? != self.draft
            || bound_target(view, &self.subject)? != self.target
        {
            return Err(conflict());
        }
        for (unit, version) in list(&self.draft["units"])?.iter().zip(&self.versions) {
            if fingerprint(&bound_target(view, unit)?) != *version {
                return Err(conflict());
            }
        }
        let announce = self.announcement();
        let primary = self.primary(ctx)?;
        let selected = if self.reviewed.is_some() {
            trigger::selected(announce, ctx.destinations)?
        } else {
            Vec::new()
        };
        if (self.reviewed.is_none()
            || announce["media"].is_null()
            || announce["media"]["mode"] == "none")
            && (!staged.blocks.is_empty() || !staged.files.is_empty())
        {
            return Err(unavailable());
        }
        if selected.iter().any(|dest| wrong_home(view, dest))
            || staged
                .files
                .iter()
                .chain(&staged.blocks)
                .any(|item| !item.is_object() || wrong_home(view, item))
        {
            return Err(unavailable());
        }
        let input = self.document_input(ctx, host, &selected, primary.as_ref(), staged)?;
        let content = host.parse(&input, &self.works)?;
        if content["document"]["version"] != 1
            || !content["document"]["blocks"].is_array()
            || !content["text"].is_string()
            || content["format"] != "recommended"
        {
            return Err(unavailable());
        }
        Ok(Document {
            primary,
            selected,
            content,
        })
    }

    pub(super) fn freeze_unsent(
        self,
        view: &impl Studio,
        ctx: Context<'_>,
        host: &impl Documents,
        staged: Staged,
        release: &mut Value,
    ) -> Result<Vec<Value>> {
        if self.review().is_none_or(|review| {
            review["id"] != release["reviewId"] || review["fingerprint"] != release["fingerprint"]
        }) || self.announcement()["mode"] != "draft"
            || !list(&self.announcement()["destinationIds"])?.is_empty()
            || release["creatorFingerprint"] != fingerprint(ctx.creator)
            || release["blockRulesRevision"] != *ctx.rules_revision
            || ctx.activation != (release["announcementActivationProtocol"] == 1)
            || view.release(text(&release["id"])?)?.is_some()
        {
            return Err(conflict());
        }
        let Document {
            primary,
            selected,
            content,
        } = self.compose(view, &ctx, host, &staged)?;
        let url = text(&primary.as_ref().ok_or_else(unavailable)?["url"])?;
        host.validate(&content, &selected, ctx.rules_revision)?;
        let previews = preview::freeze(view, host, &selected, &content, url, release)?;
        preview::verify_work_cover(
            &self.draft,
            &self.announcement()["media"],
            &staged.blocks,
            release,
        )?;
        preview::selection(view, &self.draft, &self.announcement()["media"], release)?;
        release["announcementDraftContent"] = content;
        release["announcementMediaFiles"] = json!(staged.files);
        Ok(previews)
    }

    /// A missing publication must be an authoritative read miss. Any
    /// existing row comes from the host under the exact publication ID.
    /// Never accept media, links or an earlier review ID from a request body.
    pub fn finish(
        self,
        view: &impl Studio,
        ctx: Context<'_>,
        host: &impl Documents,
        staged: Staged,
        existing: Option<Value>,
    ) -> Result<Change> {
        let Document {
            primary,
            selected,
            content,
        } = self.compose(view, &ctx, host, &staged)?;
        let announce = self.announcement();
        if let Some(publication) = existing {
            let id = self.publication_id().ok_or_else(conflict)?;
            if publication["announcementPublicationId"] != id
                || publication["idempotencyKey"] != format!("content-draft:{id}")
                || publication["creatorIdentityId"] != view.scope().creator
                || publication["tenantId"] != view.scope().tenant
                || wrong_home(view, &publication)
            {
                return Err(conflict());
            }
            return Ok(Change::Existing { publication });
        }
        let Some(mut response) = self.reviewed.as_ref().cloned() else {
            return Ok(Change::Create {
                publication: self.publication(&ctx, &content, primary.as_ref())?,
            });
        };
        let url = text(&primary.ok_or_else(unavailable)?["url"])?.to_owned();
        if ctx.rules_revision.is_null() {
            return Err(unavailable());
        }
        host.validate(&content, &selected, ctx.rules_revision)?;
        let review = &response["review"];
        let id = text(&review["id"])?.to_owned();
        if view.release(&id)?.is_some() {
            return Err(conflict());
        }
        let mut release = json!({"purpose":"announcement_draft","id":id,"draftId":self.draft["id"],"creatorId":view.scope().creator,
            "actorId":self.actor,"revision":self.draft["revision"],"reviewId":id,"fingerprint":review["fingerprint"],"state":"prepared",
            "creatorFingerprint":fingerprint(ctx.creator),"blockRulesRevision":ctx.rules_revision,"createdAt":self.at,
            "publicationFingerprints":{},"outputs":[],"completed":[],"announcementDraftContent":content,"announcementMediaFiles":staged.files});
        let previews = preview::freeze(view, host, &selected, &content, &url, &mut release)?;
        if ctx.activation {
            release["announcementActivationProtocol"] = json!(1);
        }
        let trigger = trigger::draft(announce, ctx.destinations)?;
        host.validate_trigger(&trigger)?;
        release["announcementTrigger"] = trigger;
        if serde_json::to_vec(&release)
            .map_err(|_| unavailable())?
            .len()
            > 300000
        {
            return Err(error(
                409,
                "preparation_too_large",
                "Reduce the selected announcement media before reviewing.",
            ));
        }
        response["release"] = json!({"id":id,"purpose":"announcement_draft","outputs":[],"announcementPreviews":previews});
        Ok(Change::Review {
            draft: response["draft"].clone(),
            release,
            response,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::http::{Route, Session, select};
    #[test]
    fn authoring_never_becomes_release_approval() {
        for (path, route) in [
            (
                "/api/studio/content/workflows/draft/announcement-draft",
                Route::AnnouncementDraft,
            ),
            (
                "/studio/content/workflows/draft/announcement-draft/review",
                Route::AnnouncementReview,
            ),
        ] {
            let input=select("POST",path).unwrap().parse(Session::Creator("owner"),Some("creator"),br#"{"expectedRevision":2,"releaseId":"forged","actorId":"other","action":"publish"}"#,1024).unwrap();
            assert_eq!(input.id(), "draft");
            assert_eq!(input.actor(), "owner");
            assert_eq!(input.route(), route);
            assert!(select("GET", path).is_none());
            assert!(select("POST", &format!("{path}/approve")).is_none());
        }
    }

    fn option(id: &str) -> Value {
        json!({"communityDestinationId":id,"destinationKey":id,"displayName":id,
            "available":true,"binding":{"provider":"test","targetId":id}})
    }
    #[test]
    fn trigger_preserves_choice_order_and_never_sends() {
        let options = [option("first"), option("second")];
        let selection =
            json!({"destinationIds":["second","first"],"mode":"automatic","followUpDelayMs":7000});
        let trigger = trigger::draft(&selection, &options).unwrap();
        assert_eq!(trigger["behaviour"], "draft");
        assert_eq!(trigger["destinations"][0]["binding"]["targetId"], "second");
        assert_eq!(trigger["followUp"]["destinations"], trigger["destinations"]);
        assert_eq!(
            trigger::draft(&json!({"destinationIds":[]}), &options).unwrap()["behaviour"],
            "off"
        );
    }
    #[test]
    fn duplicate_or_lost_destination_requires_rebinding() {
        let opts = [option("first"), option("first")];
        for (data, options) in [
            (json!({"destinationIds":["first"]}), opts.as_slice()),
            (json!({"destinationIds":["first","first"]}), &opts[..1]),
            (
                json!({"destinationIds":["first"],"followUp":{"destinationIds":["removed"]}}),
                &opts[..1],
            ),
        ] {
            let err = trigger::draft(&data, options).unwrap_err();
            assert_eq!((err.status, err.code), (409, "destination_unavailable"));
        }
    }
    #[test]
    fn link_segments_follow_component_encoding() {
        assert_eq!(encode("雨/雪 +#?"), "%E9%9B%A8%2F%E9%9B%AA%20%2B%23%3F");
        assert_eq!(encode("a~b!*'()"), "a~b!*'()");
    }
}
