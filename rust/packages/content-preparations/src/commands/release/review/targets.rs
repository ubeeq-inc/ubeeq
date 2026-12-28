//! Freeze an initial announcement and any follow-up without accepting or
//! sending it. A stage has one media selection shared by its destinations.
//! The private release retains a file entry for every use of that selection.
use super::{
    Context, Error, Prepared, Result, Studio, Value, announcement, bound_target, bounded, conflict,
    fingerprint, get_current, json, list, scoped, text, unavailable, wrong_home,
};
use crate::commands::{Record, access};
use announcement::{Documents, Staged};

mod documents;
mod media;

pub(super) struct Basis(String);
impl Basis {
    pub(super) fn new(view: &impl Studio, ctx: &Context<'_>, draft: &str) -> Self {
        let scope = view.scope();
        Self(fingerprint(&json!([
            scope.tenant,
            scope.creator,
            scope.cell,
            view.actor(),
            draft,
            ctx.creator,
            ctx.rules_revision,
            ctx.activation,
            ctx.destinations
        ])))
    }
}

/// A private media request, produced from the validated trigger. Stage
/// against `Targeted::outputs` and the selected subject only. Never issue
/// an alias to a caller or publish a derivative from this request.
pub struct Step {
    name: &'static str,
    media: Value,
    destinations: Vec<usize>,
}

impl Step {
    pub fn name(&self) -> &'static str {
        self.name
    }
    pub fn media(&self) -> &Value {
        &self.media
    }
}

#[must_use]
pub struct Targeted {
    record: Prepared,
    basis: Basis,
    subject: Value,
    works: Vec<String>,
    steps: Vec<Step>,
    target: String,
}

fn subject(view: &impl Studio, draft: &Value, outputs: &[Value]) -> Result<(Value, String)> {
    let gallery = list(&draft["previews"])?
        .iter()
        .find_map(|v| v["previewCollectionId"].as_str());
    let collection = gallery.or_else(|| {
        draft["units"]
            .as_array()?
            .iter()
            .find(|r| r["kind"] == "collection")?["id"]
            .as_str()
    });
    let (name, id, row) = if let Some(id) = collection {
        access(view, true)?;
        let row = view.read(Record::Collection, id)?.ok_or_else(conflict)?;
        if row["collectionId"] != id
            || !row["deletedAt"].is_null()
            || !row["archivedAt"].is_null()
            || matches!(row["status"].as_str(), Some("archived" | "deleted"))
        {
            return Err(conflict());
        }
        ("collection", id, row)
    } else {
        let first = &outputs.first().ok_or_else(unavailable)?["subject"];
        let id = text(&first["id"])?;
        let reference = list(&draft["units"])?
            .iter()
            .find(|v| v["kind"] == "work" && v["id"] == id)
            .ok_or_else(conflict)?;
        ("work", id, bound_target(view, reference)?)
    };
    if !scoped(view, &row) || wrong_home(view, &row) {
        return Err(Error::AccessDenied.into());
    }
    let slug = text(&row["slug"])?;
    Ok((
        json!({"kind":name,"id":id,"revision":row["revision"]}),
        format!("{name}s/{}", announcement::encode(slug)),
    ))
}

pub(super) fn prepare(
    view: &impl Studio,
    mut record: Prepared,
    basis: Basis,
    ctx: Context<'_>,
    host: &dyn Documents,
) -> Result<Targeted> {
    let outputs = list(&record.release["outputs"])?;
    let works = outputs
        .iter()
        .map(|output| text(&output["subject"]["id"]).map(str::to_owned))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (subject, target) = subject(view, &record.draft, outputs)?;
    let mut steps = Vec::new();
    for (name, follow) in [("initial", false), ("follow_up", true)] {
        let trigger = &record.release["announcementTrigger"];
        let step = if follow {
            let Some(step) = trigger.get("followUp") else {
                continue;
            };
            step
        } else {
            trigger
        };
        let bindings = list(&step["destinations"])?;
        if bindings.is_empty() {
            return Err(unavailable());
        }
        let destinations = ctx
            .destinations
            .iter()
            .enumerate()
            .filter_map(|(index, d)| {
                bindings
                    .iter()
                    .any(|v| {
                        v["settings"]["destinationId"] == d["communityDestinationId"]
                            && v["binding"] == d["binding"]
                    })
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        if destinations.len() != bindings.len() {
            return Err(conflict());
        }
        let selection = media::render(
            host,
            &step["media"],
            &record.draft,
            ctx.creator,
            works.len(),
        )?;
        announcement::preview::selection(view, &record.draft, &selection, &mut record.release)?;
        steps.push(Step {
            name,
            media: selection,
            destinations,
        });
    }
    record.release["collectionBaselines"] = json!({});
    Ok(Targeted {
        record,
        basis,
        subject,
        works,
        steps,
        target,
    })
}

impl Targeted {
    pub fn subject(&self) -> &Value {
        &self.subject
    }
    pub fn works(&self) -> &[String] {
        &self.works
    }
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
    pub fn outputs(&self) -> &[Value] {
        self.record.release["outputs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn collections(&self) -> impl Iterator<Item = &Value> {
        self.record.draft["units"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["kind"] == "collection")
    }

    fn current(&self, view: &impl Studio, ctx: &Context<'_>) -> Result<()> {
        access(view, false)?;
        let draft = get_current(view, text(&self.record.draft["id"])?)?;
        if self.basis.0 != Basis::new(view, ctx, &fingerprint(&draft)).0
            || view.release(text(&self.record.release["id"])?)?.is_some()
            || subject(view, &self.record.draft, self.outputs())?
                != (self.subject.clone(), self.target.clone())
        {
            return Err(conflict());
        }
        for unit in list(&draft["units"])? {
            bound_target(view, unit)?;
        }
        let mut sources = json!({"announcementMediaSources":{}});
        for step in &self.steps {
            announcement::preview::selection(view, &self.record.draft, &step.media, &mut sources)?;
        }
        if sources["announcementMediaSources"] != self.record.release["announcementMediaSources"] {
            return Err(conflict());
        }
        Ok(())
    }

    /// Supply the current private baseline for each collection and the
    /// previously staged media for each step. All reads, including the
    /// destination catalog and misses, must remain guarded through commit.
    /// A failure yields no release or approval. Missing receipts still
    /// require full document validation and yield `Ok(None)`. Only store
    /// an independently verified pending object, then restart the entire
    /// review against fresh evidence before attempting a commit.
    pub fn finish(
        mut self,
        view: &impl Studio,
        ctx: Context<'_>,
        origin: &str,
        host: &impl Documents,
        mut baseline: impl FnMut(&str) -> Result<Value>,
        mut staged: impl FnMut(&Step) -> Result<Staged>,
    ) -> Result<Option<Prepared>> {
        self.current(view, &ctx)?;
        let url = documents::link(origin, ctx.creator, &self.target)?;
        let mut captured = json!({});
        for reference in self.collections() {
            let id = text(&reference["id"])?;
            let evidence = baseline(id)?;
            let value = &evidence["value"];
            if !scoped(view, value)
                || wrong_home(view, value)
                || wrong_home(view, &evidence)
                || value["collectionId"] != id
                || value["schemaVersion"] != 1
                || !value["initialized"].is_boolean()
                || value["revision"].as_u64().is_none()
                || !value["releasedWorkIds"].is_array()
                || !value["evidence"].is_array()
                || !value["reservations"].is_array()
                || evidence
                    .get("stored")
                    .is_none_or(|s| wrong_home(view, s) || (!s.is_null() && !s.is_object()))
            {
                return Err(conflict());
            }
            captured[id] = evidence;
        }
        self.record.release["collectionBaselines"] = captured;
        let mut previews = Vec::new();
        let mut complete = true;
        for step in &self.steps {
            let input = staged(step)?;
            announcement::preview::verify_work_cover(
                &self.record.draft,
                &step.media,
                &input.blocks,
                &self.record.release,
            )?;
            complete &= media::verify(view, step, &input, &self.works)?;
            for index in &step.destinations {
                let destination = ctx.destinations.get(*index).ok_or_else(conflict)?;
                let result = documents::Destination {
                    rules: ctx.rules_revision,
                    creator: ctx.creator,
                    step: step.name,
                    works: &self.works,
                    destination,
                    url: &url,
                    staged: &input,
                }
                .render(host, &mut self.record)?;
                previews.push(result);
                bounded(&self.record.release)?;
            }
        }
        self.current(view, &ctx)?;
        self.record.response["release"]["announcementPreviews"] = json!(previews);
        Ok(complete.then_some(self.record))
    }
}
