use super::{
    Editor, Effect, Error, Record, Result, Setups, Transaction, Value, access, conflict, error,
    fingerprint, identifier, json, manager, objects, presets, put, revision, scoped, target, text,
    versions,
};
use std::collections::VecDeque;

struct Pending {
    draft: bool,
    id: String,
    command: String,
    digest: String,
    incoming: Value,
}

/// This cursor is an optimization for one request, never authoritative.
/// After a restart, rebuild it from the original request. Only committed
/// receipts and matching scoped records advance it.
pub struct Restore {
    identity: [String; 4],
    remaining: VecDeque<Pending>,
    ids: Vec<String>,
}

pub enum Step {
    /// Commit all writes and conditions atomically. Re-enter with fresh
    /// authority and a new snapshot, even after a lost acknowledgement.
    Commit(Transaction),
    /// This is the only successful reply to send to the caller.
    Finished(Value),
}

fn identity(view: &impl Editor) -> [String; 4] {
    let s = view.scope();
    [s.tenant, s.cell, s.creator, view.actor()].map(str::to_owned)
}

impl Restore {
    pub(super) fn new(
        view: &impl Editor,
        key: &str,
        drafts: Vec<Value>,
        history: Vec<Value>,
    ) -> Result<Self> {
        let mut ids = vec![];
        let mut remaining = VecDeque::new();
        for (draft, rows) in [(true, drafts), (false, history)] {
            for incoming in rows {
                let old = identifier(text(&incoming["id"])?)?;
                let id = fingerprint(&json!([key, view.scope().creator, old]))[..40].to_owned();
                let (action, parts) = if draft {
                    ids.push(id.clone());
                    ("restore-preparation", json!([key, old]))
                } else {
                    ("restore-preset", json!([key, old, incoming["revision"]]))
                };
                let command = fingerprint(&parts);
                let digest = fingerprint(&json!({"action":action,"incoming":incoming}));
                remaining.push_back(Pending {
                    draft,
                    id,
                    command,
                    digest,
                    incoming,
                });
            }
        }
        Ok(Self {
            identity: identity(view),
            remaining,
            ids,
        })
    }

    pub fn next(&mut self, view: &impl Setups, at: &str) -> Result<Step> {
        access(view, false)?;
        if identity(view) != self.identity {
            return Err(Error::AccessDenied.into());
        }
        time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::InvalidInput)?;
        while let Some(item) = self.remaining.front() {
            if let Some(receipt) = view.read(Record::Receipt, &item.command)? {
                if receipt["digest"] != item.digest {
                    return Err(error(
                        409,
                        "revision_conflict",
                        "This operation identity was used with different content.",
                    ));
                }
                if receipt["result"] != item.id {
                    return Err(conflict());
                }
                if item.draft {
                    let row = view.read(Record::Draft, &item.id)?.ok_or_else(conflict)?;
                    if !scoped(view, &row) || row["id"] != item.id || row["actorId"] != view.actor()
                    {
                        return Err(conflict());
                    }
                } else if !versions(view, &item.id)?
                    .iter()
                    .any(|p| p["revision"] == item.incoming["revision"])
                {
                    return Err(conflict());
                }
                self.remaining.pop_front();
                continue;
            }
            let mut writes = Vec::new();
            if item.draft {
                if view.read(Record::Draft, &item.id)?.is_some() {
                    return Err(conflict());
                }
                let d = rebind(view, item, at)?;
                put(view, &d, &mut writes)?;
            } else {
                let mut p = item.incoming.clone();
                let rev = revision(&p["revision"])?;
                let history = versions(view, &item.id)?;
                let current = presets(view)?.into_iter().find(|r| r["id"] == item.id);
                if current.as_ref() != history.first()
                    || current.is_some_and(|r| r["revision"].as_u64().is_none_or(|n| n >= rev))
                {
                    return Err(conflict());
                }
                p["id"] = json!(item.id);
                p["creatorId"] = json!(view.scope().creator);
                presets::version(&mut writes, p)?;
            }
            writes.push(Effect::InsertReceipt {
                id: item.command.clone(),
                value: json!({"digest":item.digest,"result":item.id,"createdAt":at}),
            });
            return Ok(Step::Commit(Transaction {
                result: json!(item.id),
                writes,
            }));
        }
        Ok(Step::Finished(
            json!({"workflowIds":self.ids,"destinationBindingsRequireReview":true,"publicationsActivated":false}),
        ))
    }
}

fn reference(view: &impl Editor, r: &mut Value) -> Result<()> {
    let pending = || {
        error(
            409,
            "content_pending",
            "Restore this preparation’s canonical content before its workflow.",
        )
    };
    let kind = match text(&r["kind"])? {
        "work" => Record::Work,
        "collection" => {
            manager(view, false)?;
            Record::Collection
        }
        _ => return Err(Error::InvalidInput.into()),
    };
    let row = view
        .read(kind, identifier(text(&r["id"])?)?)?
        .ok_or_else(pending)?;
    r["revision"] = row.get("revision").cloned().unwrap_or(json!(0));
    target(view, r).map_err(|e| {
        if e == Error::NotFound {
            pending()
        } else {
            e.into()
        }
    })?;
    Ok(())
}

fn rebind(view: &impl Editor, item: &Pending, at: &str) -> Result<Value> {
    let mut d = item.incoming.clone();
    d["id"] = json!(item.id);
    d["tenantId"] = json!(view.scope().tenant);
    d["creatorId"] = json!(view.scope().creator);
    d["actorId"] = json!(view.actor());
    d["createdAt"] = json!(at);
    d["updatedAt"] = json!(at);
    d["revision"] = json!(1);
    for r in d["units"].as_array_mut().ok_or(Error::InvalidInput)? {
        reference(view, r)?;
    }
    if let Some(r) = d["entry"].get_mut("target") {
        reference(view, r)?;
    }
    if d["arrangement"] == "collection" || d["entry"]["intent"] == "collection" {
        manager(view, true)?;
    }
    if let Some(changes) = d.get_mut("changes") {
        reference(view, &mut changes["target"])?;
        changes["state"] = json!("draft");
    }
    if let Some(h) = d.get_mut("hierarchy") {
        for child in h["children"].as_array_mut().ok_or(Error::InvalidInput)? {
            if child["kind"] != "collection" {
                return Err(Error::InvalidInput.into());
            }
            reference(view, child)?;
        }
        h["state"] = json!("draft");
    }
    for preview in d["previews"].as_array_mut().ok_or(Error::InvalidInput)? {
        if !preview.is_object() {
            return Err(Error::InvalidInput.into());
        }
        reference(view, &mut preview["target"])?;
    }
    for o in d["objects"].as_array_mut().ok_or(Error::InvalidInput)? {
        for field in ["existingWork", "existingCollection", "result"] {
            if let Some(r) = o.get_mut(field) {
                if field == "existingWork" && r["kind"] != "work"
                    || field == "existingCollection" && r["kind"] != "collection"
                {
                    return Err(Error::InvalidInput.into());
                }
                reference(view, r)?;
            }
        }
        if let Some(file_id) = o["sourceFileId"].as_str() {
            let checksum = o["checksum"].as_str().unwrap_or_default();
            let valid = view.read(Record::SourceFile, file_id)?.is_some_and(|file| {
                objects::file_ok(view, file_id, &file)
                    && file.get("cellId").is_none_or(|v| v == view.scope().cell)
                    && file["uploadState"] == "ready"
                    && checksum.len() == 64
                    && checksum
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                    && file["checksumSha256"] == checksum
            });
            if !valid {
                o.as_object_mut()
                    .ok_or(Error::InvalidInput)?
                    .remove("sourceFileId");
                o["state"] = json!("failed");
                o["error"] =
                    json!("Upload and rebind the original in this deployment before publication.");
            }
        }
    }
    Ok(d)
}
