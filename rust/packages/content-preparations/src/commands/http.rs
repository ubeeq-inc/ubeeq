//! Verified creator requests for the private preparation API. This module
//! plans effects only. Hosts commit with guarded reads, then complete any
//! upload or save continuation before sending their response.
use super::{
    Action, Catalogue, Edit, Error, Preset, Result, Setups, Transaction, Value, access,
    collection_choices, command, conflict, contents, detail, error, get, invalid, json, preset,
    presets, review_save, revision, standalone_images, summaries, versions,
};
mod request;
pub use request::{Matched, Reply, Request, Route, Session, select};

/// Supply actual choices for the verified home. Return Unavailable if the
/// editor cannot supply all features represented in the capability response.
pub struct Capabilities {
    pub offerings: Vec<Value>,
    pub announcement_destinations: Vec<Value>,
    pub destinations: Vec<Value>,
    pub management_url: String,
}

pub trait Studio: Catalogue + Setups {
    fn enabled(&self) -> bool;
    fn durable_drafts(&self) -> bool;
    fn uploads_enabled(&self) -> bool;
    fn capabilities(&self) -> super::super::Result<Capabilities>;
    /// All historical versions in stable storage order, including archived setups.
    fn preset_versions(&self) -> super::super::Result<Vec<Value>> {
        Err(Error::Unavailable)
    }
    /// Return a release from this exact Creator, tenant and cell. Bind
    /// the result or a miss to the host's guarded read set.
    fn release(&self, _id: &str) -> super::super::Result<Option<Value>> {
        Err(Error::Unavailable)
    }
    /// Check the stored actor independently of the current requester.
    /// A collection needs a current manager or administrator.
    fn release_actor_allowed(&self, _actor: &str, _manager: bool) -> super::super::Result<bool> {
        Err(Error::Unavailable)
    }
    fn drafts(&self) -> super::super::Result<Vec<Value>>;
    /// At most one active save may own this draft. Validate the scoped
    /// operation inventory before returning it. Re-read after any conflict.
    fn accepted(&self, id: &str) -> super::super::Result<Option<Value>>;
}

/// Storage and role evidence supplied by the authorized host. A durable
/// draft does not grant permission to arrange collections or publish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntakeCapabilities {
    pub durable_drafts: bool,
    pub can_manage_collections: bool,
}

impl IntakeCapabilities {
    /// Project the same document for synchronous and asynchronous hosts.
    /// Supply `None` only for the intake-only request. For the full request
    /// authorize and load every list before calling this function. An
    /// unavailable inventory is an error, not an empty list.
    pub fn response(self, details: Option<Capabilities>) -> Value {
        let arrangements = if self.can_manage_collections {
            json!(["work", "collection", "separate_works"])
        } else {
            json!(["work", "separate_works"])
        };
        let mut data = json!({"durableDrafts":self.durable_drafts,"arrangements":arrangements});
        if let Some(c) = details {
            data["intake"] = json!({"images":["image/jpeg","image/png","image/webp","image/avif"],"writing":["article","literature"],"files":true,"existingWorks":true});
            data["previews"] = json!({"uploaded":true,"image":true,"textRange":true,"timeRange":{"available":false,"code":"unsupported_operation","alternative":"Upload a prepared clip or sample; source references remain available."}});
            data["offerings"] = Value::Array(c.offerings);
            data["announcementDestinations"] = Value::Array(c.announcement_destinations);
            data["destinations"] = Value::Array(c.destinations);
            data["managementUrl"] = json!(c.management_url);
        }
        data
    }
}

fn capabilities(view: &impl Studio, full: bool) -> Result<Value> {
    let can_manage_collections = match view.authorize(view.actor(), true) {
        Ok(()) => true,
        Err(Error::AccessDenied) => false,
        Err(e) => return Err(e.into()),
    };
    let intake = IntakeCapabilities {
        durable_drafts: view.durable_drafts(),
        can_manage_collections,
    };
    Ok(intake.response(if full {
        Some(view.capabilities()?)
    } else {
        None
    }))
}

/// A plain response, a private save continuation, or an upload whose
/// descriptor must be freshly authorized. These outcomes are disjoint.
pub enum Plan {
    /// A private byte response. A host must verify the sealed selection
    /// and recheck its read guards before returning the bytes.
    ReviewMedia(super::review_media::Read),
    /// Unsent authoring or private review. Every input is supplied by the host.
    Announcement(Box<super::announcement::Request>),
    Previews(super::representations::Preparation),
    Control(super::release::Control),
    Ready(Transaction),
    /// A multi-command import. Only Step::Finished is a response.
    Restore(super::archive::Restore),
    /// One guarded catalogue edit. Its effects and receipt are atomic.
    ApplyChanges(super::changes::Applied),
    Recover {
        transaction: Transaction,
        draft_id: String,
        operation_id: String,
    },
    DescribeUpload(Transaction),
    /// Pass the same authorized request to [`super::release::review::prepare`]
    /// with the configured release driver. A private save review can never
    /// be presented as a publication review.
    ReleaseReview,
    /// Pass the verified request to [`super::release::review::accept::plan`].
    /// Wait for the guarded commit and release driver before returning status.
    AcceptRelease,
}

pub(super) fn read(result: Value) -> Plan {
    Plan::Ready(Transaction {
        result,
        writes: vec![],
    })
}
fn save(view: &impl Studio, edit: Edit<'_>, op: &str, at: &str) -> Result<Plan> {
    let mut transaction = command(view, op, at, Action::Save(edit))?;
    if transaction.result["state"] == "saved_incomplete" {
        transaction.result = transaction.result["draft"].take();
        return Ok(Plan::Ready(transaction));
    }
    Ok(Plan::Recover {
        transaction,
        draft_id: edit.id.to_owned(),
        operation_id: op.to_owned(),
    })
}
fn resume(view: &impl Studio, id: &str, at: &str) -> Result<Plan> {
    let draft = get(view, id)?;
    if draft["state"] != "accepted" {
        return Ok(read(draft));
    }
    let Some(operation) = view.accepted(id)? else {
        return Ok(read(draft));
    };
    let original = &operation["draft"];
    if original["id"] != id
        || operation["state"] != "accepted"
        || !super::super::scoped(view, original)
    {
        return Err(conflict());
    }
    let edit = Edit {
        id,
        expected_revision: revision(&original["revision"])?,
    };
    save(view, edit, super::text(&operation["id"])?, at)
}

/// Generate a new server ID for opens, reviews or captures. Other commands
/// ignore it. Never accept a caller-provided clock or server ID.
pub fn plan(view: &impl Studio, request: &Request, new_id: &str, at: &str) -> Result<Plan> {
    if request.actor != view.actor() || request.creator != view.scope().creator {
        return Err(Error::AccessDenied.into());
    }
    access(view, false)?;
    let route = request.route;
    let id = request.id();
    if !request.read
        && !view.enabled()
        && !matches!(
            route,
            Route::Save | Route::Resume | Route::CancelRelease | Route::ResumeRelease
        )
    {
        return Err(error(
            503,
            "workflow_disabled",
            "New content operations are temporarily unavailable. Saved preparations and accepted releases are retained.",
        ));
    }
    let body = &request.body;
    let op = body["operationId"].as_str().unwrap_or_default();
    let edit = Edit {
        id,
        expected_revision: body["expectedRevision"].as_u64().unwrap_or(u64::MAX),
    };
    let action = match route {
        Route::AnnouncementReview | Route::AnnouncementDraft => {
            return Ok(Plan::Announcement(Box::new(super::announcement::begin(
                view,
                edit,
                (route == Route::AnnouncementReview).then_some(new_id),
                at,
            )?)));
        }
        Route::ReviewMedia => {
            let (output, component) = request.media.as_ref().ok_or(Error::InvalidInput)?;
            return Ok(Plan::ReviewMedia(super::review_media::select(
                view,
                id,
                request.object_id(),
                output,
                component,
                request.head,
                at,
            )?));
        }
        Route::Previews => {
            return Ok(Plan::Previews(super::representations::start(
                view,
                edit,
                &body["recipes"],
            )?));
        }
        Route::ReleaseStatus => return Ok(read(super::release::status(view, id)?)),
        Route::CancelRelease => return super::release::cancel(view, edit, at),
        Route::ResumeRelease => return Ok(Plan::Control(super::release::resume(view, id)?)),
        Route::Export => return Ok(read(super::archive::export(view)?)),
        Route::Restore => {
            return Ok(Plan::Restore(super::archive::restore(
                view,
                body["restoreId"].as_str().unwrap_or_default(),
                &body["archive"],
            )?));
        }
        Route::List => return Ok(read(json!({"items":summaries(view,&view.drafts()?)?}))),
        Route::Get => return Ok(read(detail(view, id)?)),
        Route::Contents => return Ok(read(contents(view, id)?)),
        Route::Collections => return Ok(read(collection_choices(view)?)),
        Route::Standalone => return Ok(read(standalone_images(view)?)),
        Route::Intake | Route::Capabilities => {
            return Ok(read(capabilities(view, route == Route::Capabilities)?));
        }
        Route::Presets => return Ok(read(json!({"items":presets(view)?}))),
        Route::Versions => return Ok(read(json!({"items":versions(view,id)?}))),
        Route::Begin => Action::Begin {
            entry: &body["entry"],
            new_id,
        },
        Route::Revise => Action::Revise(edit, &body["patch"]),
        Route::Add => Action::Object(edit, &body["object"]),
        Route::Complete => Action::CompleteUpload(edit, request.object_id()),
        Route::Refresh => Action::Refresh(edit),
        Route::Cancel => Action::Cancel(edit),
        Route::ApplyChanges => {
            return Ok(Plan::ApplyChanges(super::changes::apply(
                view,
                edit,
                op,
                body["reviewId"].as_str().unwrap_or_default(),
                body["fingerprint"].as_str().unwrap_or_default(),
                at,
            )?));
        }
        Route::AcceptRelease => return Ok(Plan::AcceptRelease),
        Route::Review => {
            return if body["action"] == "save" {
                Ok(Plan::Ready(review_save(view, edit, new_id, at)?))
            } else {
                Ok(Plan::ReleaseReview)
            };
        }
        Route::Resume => return resume(view, id, at),
        Route::Save => return save(view, edit, op, at),
        Route::Stage => {
            if !view.uploads_enabled() {
                return Err(error(
                    503,
                    "unsupported_operation",
                    "Staged uploads are unavailable.",
                ));
            }
            let staged = command(view, op, at, Action::StageUpload(edit, &body["upload"]))?;
            return Ok(Plan::DescribeUpload(staged));
        }
        Route::Capture => {
            return Ok(Plan::Ready(preset(
                view,
                op,
                at,
                Preset::Capture {
                    source: edit,
                    new_id,
                    input: &body["preset"],
                },
            )?));
        }
        Route::Change => {
            return Ok(Plan::Ready(preset(
                view,
                op,
                at,
                Preset::Change {
                    preset: edit,
                    input: &body["patch"],
                },
            )?));
        }
        Route::Apply | Route::ApplyReviewed => {
            let reviewed_revision = match body.get("expectedPresetRevision") {
                None if route == Route::Apply => None,
                value => Some(
                    value
                        .and_then(Value::as_u64)
                        .filter(|&n| n > 0)
                        .ok_or_else(|| invalid("Choose a valid reviewed preset version."))?,
                ),
            };
            let command = Preset::Apply {
                target: edit,
                id: body["presetId"].as_str().unwrap_or_default(),
                reviewed_revision,
            };
            return Ok(Plan::Ready(preset(view, op, at, command)?));
        }
    };
    Ok(Plan::Ready(command(view, op, at, action)?))
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn intake_never_contains_private_inventory() {
        for durable_drafts in [false, true] {
            for manager in [false, true] {
                let scope = IntakeCapabilities {
                    durable_drafts,
                    can_manage_collections: manager,
                };
                let arrangements = if manager {
                    json!(["work", "collection", "separate_works"])
                } else {
                    json!(["work", "separate_works"])
                };
                assert_eq!(
                    scope.response(None),
                    json!({"arrangements":arrangements,"durableDrafts":durable_drafts})
                );
                let response = scope.response(Some(Capabilities {
                    offerings: vec![json!({"id":"b"}), json!({"id":"a"})],
                    announcement_destinations: vec![json!({"id":"notify"})],
                    destinations: vec![json!({"id":"publish","available":false})],
                    management_url: "/settings?creatorId=a%2Fb".into(),
                }));
                assert_eq!(response["arrangements"], arrangements);
                assert_eq!(response["durableDrafts"], durable_drafts);
                assert_eq!(response["offerings"], json!([{"id":"b"},{"id":"a"}]));
                assert_eq!(
                    response["announcementDestinations"],
                    json!([{"id":"notify"}])
                );
                assert_eq!(
                    response["destinations"],
                    json!([{"id":"publish","available":false}])
                );
                assert_eq!(response["managementUrl"], "/settings?creatorId=a%2Fb");
                assert_eq!(response["previews"]["timeRange"]["available"], false);
            }
        }
    }
}
