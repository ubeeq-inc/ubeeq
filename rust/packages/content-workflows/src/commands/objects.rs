//! Attach content to a draft or verify a previously staged source.
//! The caller must recheck authorization on every request, including
//! replays, and condition the transaction on all consulted records.
use super::*;
use std::collections::BTreeSet;
mod blocks;
pub use blocks::content_asset_references;
pub(super) fn check_body(value: &Value) -> Result<()> {
    blocks::check(value)
}
pub mod stage;

#[derive(Debug)]
pub struct ObjectCommand<'a> {
    edit: Edit<'a>,
    action: Input<'a>,
}
#[derive(Debug, Clone, Copy)]
enum Input<'a> {
    Add(&'a Value),
    Complete(&'a str),
}

/// Resolve these keys exclusively within the selected Creator and home cell.
#[derive(Debug, PartialEq, Eq)]
pub enum Required {
    None,
    Profile(Unit),
    Assets(BTreeSet<String>),
    Original(String),
}

/// The host computes the digest from bounded immutable bytes. Neither
/// original metadata nor a checksum supplied by a caller is proof.
pub struct InspectedOriginal<'a> {
    pub inspected: &'a Value,
    pub current: Option<&'a Value>,
    pub sha256: &'a str,
}

/// None for profile or original means confirmed absence. Abort on any
/// read error. Provide an explicit None per missing canonical asset.
#[derive(Default)]
pub struct Evidence<'a> {
    pub can_manage: bool,
    pub profile: Option<&'a Value>,
    pub assets: BTreeMap<String, Option<&'a Value>>,
    pub original: Option<InspectedOriginal<'a>>,
}

fn too_large() -> Error {
    invalid("This preparation is too large. Split it into smaller batches.")
}
fn unavailable() -> Error {
    Error {
        status: 404,
        code: "not_found",
        message: "Choose available content owned by this Creator Identity.",
    }
}
fn unsupported(message: &'static str) -> Error {
    Error {
        status: 400,
        code: "unsupported_operation",
        message,
    }
}
fn changed() -> Error {
    conflict("This preparation changed. Reload its current draft before saving.")
}
fn held() -> Error {
    Error {
        status: 400,
        code: "content_held",
        message: "Writing references an unavailable asset.",
    }
}
fn write_first() -> Error {
    invalid("Write some content or choose a completed upload.")
}
fn pending() -> Error {
    Error {
        status: 409,
        code: "processing_pending",
        message: "Complete the staged upload before continuing.",
    }
}
fn no_original() -> Error {
    Error {
        status: 400,
        code: "missing_original",
        message: "Choose a completed, available original owned by this Creator.",
    }
}
pub(super) fn present(value: &Value) -> bool {
    !value.is_null() && value != "" && value != false && value.as_f64() != Some(0.)
}
fn without_extension(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(_, ext)| !ext.is_empty())
        .map(|(root, _)| root)
        .unwrap_or(name)
}
pub(super) fn objects(row: &Value) -> Result<&[Value]> {
    row["objects"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(damaged)
}
fn find<'a>(row: &'a Value, id: &str) -> Result<&'a Value> {
    let mut rows = objects(row)?.iter().filter(|v| v["id"] == id);
    let object = rows.next().ok_or_else(pending)?;
    if rows.next().is_some() {
        return Err(damaged());
    }
    Ok(object)
}
fn media(file: &Value) -> &str {
    match file["sourceKind"].as_str() {
        Some("document") => "literature",
        Some(name @ ("image" | "video" | "audio")) => name,
        _ => "mixed",
    }
}

impl<'a> ObjectCommand<'a> {
    pub fn append(id: &'a str, body: &'a Value) -> Result<Self> {
        let item = body
            .get("object")
            .filter(|v| v.is_object())
            .ok_or_else(write_first)?;
        if let Some(value) = item.get("body") {
            blocks::check(value)?
        }
        Self::parse(
            id,
            body,
            Input::Add(item),
            json!({"id":id,"action":"object","input":item}),
        )
    }
    pub fn complete(id: &'a str, object_id: &'a str, body: &'a Value) -> Result<Self> {
        if !valid_id(object_id) {
            return Err(pending());
        }
        Self::parse(
            id,
            body,
            Input::Complete(object_id),
            json!({"id":id,"action":"complete-upload","objectId":object_id}),
        )
    }
    fn parse(id: &'a str, body: &'a Value, action: Input<'a>, mut identity: Value) -> Result<Self> {
        if let Some(revision) = body.get("expectedRevision") {
            identity["expectedRevision"] = revision.clone()
        }
        Ok(Self {
            edit: Edit::parse(id, body, identity)?,
            action,
        })
    }
    pub fn operation_id(&self) -> &str {
        self.edit.operation
    }
    pub fn workflow_id(&self) -> &str {
        self.edit.id
    }
    fn new_id(&self) -> String {
        fingerprint(&json!([self.edit.id, self.edit.operation]))[..40].to_owned()
    }

    /// Read the current draft before resolving a completion. The request
    /// cannot substitute a different source. For a receipt skip catalogue
    /// reads, but still authorize collection access and inspect originals.
    pub fn dependencies(
        &self,
        scope: Scope<'_>,
        draft: Option<&Value>,
        can_manage: bool,
        receipt: Option<&Value>,
    ) -> Result<Required> {
        let input = match self.action {
            Input::Complete(id) => {
                let row = draft
                    .filter(|r| scope.owns_draft(r) && r["id"] == self.edit.id)
                    .ok_or_else(missing)?;
                let file = find(row, id)?["sourceFileId"]
                    .as_str()
                    .filter(|s| valid_id(s))
                    .ok_or_else(pending)?;
                return Ok(Required::Original(file.to_owned()));
            }
            Input::Add(item) => item,
        };
        if present(&input["sourceFileId"]) {
            let file = input["sourceFileId"]
                .as_str()
                .filter(|s| valid_id(s))
                .ok_or_else(no_original)?;
            return Ok(Required::Original(file.to_owned()));
        }
        if receipt.is_none() {
            self.edit.editable(scope, draft)?;
        }
        let collection = present(&input["collection"]);
        if collection || present(&input["work"]) {
            let target = if collection {
                &input["collection"]
            } else {
                &input["work"]
            };
            if collection
                && (target["kind"] != "collection"
                    || draft.is_some_and(|r| {
                        receipt.is_none() && r["entry"]["target"]["kind"] == "work"
                    }))
            {
                return Err(unsupported("Include child groupings in a Volume."));
            }
            let unit = references::requested_target(target, can_manage)?;
            return Ok(if receipt.is_some() {
                Required::None
            } else {
                Required::Profile(unit)
            });
        }
        if receipt.is_some() {
            return Ok(Required::None);
        }
        if !matches!(input["media"].as_str(), Some("literature" | "article"))
            || input["text"]
                .as_str()
                .is_none_or(|s| blocks::trim(s).is_empty())
        {
            return Err(write_first());
        }
        let mut assets = BTreeSet::new();
        if let Some(body) = input.get("body") {
            blocks::stored(body, &mut assets)?;
        }
        Ok(Required::Assets(assets))
    }

    /// Check ownership and lifecycle before opening a private byte stream.
    /// The host also verifies its storage prefix, byte limit and actual size.
    pub fn check_original(&self, scope: Scope<'_>, id: &str, file: Option<&Value>) -> Result<()> {
        if file.is_none_or(|file| {
            file["fileId"] != id
                || file["creatorId"] != scope.creator
                || file
                    .get("tenantId")
                    .is_some_and(|tenant| tenant != scope.tenant)
                || file["uploadState"] != "ready"
                || !matches!(file.get("restricted"), None | Some(Value::Bool(false)))
        }) {
            return Err(match self.action {
                Input::Complete(_) => pending(),
                Input::Add(_) => no_original(),
            });
        }
        Ok(())
    }
    fn verify(
        &self,
        scope: Scope<'_>,
        id: &str,
        original: Option<&InspectedOriginal<'_>>,
    ) -> Result<()> {
        self.check_original(scope, id, original.map(|o| o.inspected))?;
        let source = original.ok_or_else(damaged)?;
        if source.current != Some(source.inspected) {
            return Err(changed());
        }
        if source.sha256.len() != 64
            || !source
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || source
                .inspected
                .get("checksumSha256")
                .is_some_and(|sha| present(sha) && sha != source.sha256)
        {
            return Err(damaged());
        }
        Ok(())
    }

    fn replay(
        &self,
        scope: Scope<'_>,
        receipt: &Value,
        source: Option<&InspectedOriginal<'_>>,
    ) -> Result<Plan> {
        self.edit.replay(scope, receipt, |result| {
            if result["state"] != "draft" {
                return false;
            }
            let item = match self.action {
                Input::Complete(id) => find(result, id).ok(),
                Input::Add(_) => objects(result)
                    .ok()
                    .and_then(|items| items.last())
                    .filter(|v| {
                        v["id"] == self.new_id() && v["operationId"] == self.edit.operation
                    }),
            };
            item.is_some_and(|o| match source {
                Some(file) => {
                    o["sourceFileId"] == file.inspected["fileId"]
                        && o["checksum"] == file.sha256
                        && o["state"] == "ready"
                }
                None => match self.action {
                    Input::Add(input) if present(&input["collection"]) => {
                        o["existingCollection"] == input["collection"] && o["state"] == "reference"
                    }
                    Input::Add(input) if present(&input["work"]) => {
                        o["existingWork"] == input["work"] && o["state"] == "reference"
                    }
                    Input::Add(input) => {
                        o["text"] == input["text"]
                            && o["media"] == input["media"]
                            && o["provenance"] == "authored"
                    }
                    _ => false,
                },
            })
        })
    }

    pub fn plan(
        &self,
        scope: Scope<'_>,
        draft: Option<&Value>,
        receipt: Option<&Value>,
        evidence: Evidence<'_>,
        now: &str,
    ) -> Result<Plan> {
        let required = self.dependencies(scope, draft, evidence.can_manage, receipt)?;
        let original = if let Required::Original(id) = &required {
            self.verify(scope, id, evidence.original.as_ref())?;
            evidence.original.as_ref()
        } else {
            None
        };
        if let Some(receipt) = receipt {
            return self.replay(scope, receipt, original);
        }
        let rev = self.edit.editable(scope, draft)?;
        let mut row = draft.ok_or_else(missing)?.clone();
        match self.action {
            Input::Complete(id) => {
                let file = original.ok_or_else(damaged)?;
                let item = row["objects"]
                    .as_array_mut()
                    .and_then(|a| a.iter_mut().find(|v| v["id"] == id))
                    .ok_or_else(changed)?;
                if item["sourceFileId"] != file.inspected["fileId"] {
                    return Err(changed());
                }
                item["state"] = json!("ready");
                item["checksum"] = json!(file.sha256);
            }
            Input::Add(input) => {
                let mut item = json!({"id":self.new_id(),"operationId":self.edit.operation,"role":"original","targets":[],"state":"ready"});
                match required {
                    Required::Original(_) => {
                        let file = original.ok_or_else(damaged)?;
                        item["filename"] = json!(
                            file.inspected["originalFilename"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Uploaded file")
                        );
                        item["media"] = json!(media(file.inspected));
                        item["sourceFileId"] = file.inspected["fileId"].clone();
                        item["checksum"] = json!(file.sha256);
                        item["provenance"] = json!("uploaded_original");
                    }
                    Required::Profile(unit) => {
                        attach(scope, &unit, evidence.profile, input, &mut row, &mut item)?
                    }
                    Required::Assets(ids) => {
                        author(scope, input, &ids, &evidence.assets, &mut item)?
                    }
                    Required::None => return Err(damaged()),
                }
                if !present(&row["title"]) {
                    let title = match input.get("title") {
                        Some(s) if present(s) => s
                            .as_str()
                            .ok_or_else(|| invalid("Invalid intake object."))?,
                        _ => without_extension(item["filename"].as_str().ok_or_else(damaged)?),
                    };
                    row["title"] = json!(blocks::prefix(title, 300)?);
                }
                push(&mut row, item)?;
            }
        }
        self.edit.save(row, now, rev)
    }
}

fn push(row: &mut Value, item: Value) -> Result<()> {
    row["objects"]
        .as_array_mut()
        .ok_or_else(damaged)?
        .push(item);
    if row["arrangementConfirmed"] != true {
        row["arrangement"] =
            crate::intake::infer(&row["entry"], objects(row)?)?["arrangement"].clone();
    }
    Ok(())
}

fn author(
    scope: Scope<'_>,
    input: &Value,
    ids: &BTreeSet<String>,
    assets: &BTreeMap<String, Option<&Value>>,
    item: &mut Value,
) -> Result<()> {
    for id in ids {
        let asset = assets.get(id).ok_or_else(damaged)?.ok_or_else(held)?;
        if asset["assetId"] != id.as_str()
            || asset["creatorId"] != scope.creator
            || asset["tenantId"] != scope.tenant
            || present(&asset["deletedAt"])
        {
            return Err(held());
        }
    }
    item["filename"] = json!(
        input["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Writing")
    );
    item["provenance"] = json!("authored");
    item["media"] = input["media"].clone();
    item["text"] = input["text"].clone();
    if let Some(title) = input.get("title") {
        item["title"] = title.clone()
    }
    if let Some(body) = input.get("body") {
        item["body"] = blocks::stored(body, &mut BTreeSet::new())?;
    }
    Ok(())
}

fn attach(
    scope: Scope<'_>,
    unit: &Unit,
    profile: Option<&Value>,
    input: &Value,
    row: &mut Value,
    item: &mut Value,
) -> Result<()> {
    let profile = profile.ok_or_else(unavailable)?;
    let revision = references::profile_revision(profile, scope, unit)?;
    let collection = present(&input["collection"]);
    let target = if collection {
        &input["collection"]
    } else {
        &input["work"]
    };
    if target["revision"].as_f64() != Some(revision as f64) {
        return Err(conflict("The content changed. Refresh its preparation."));
    }
    item["filename"] = profile["title"].clone();
    item["state"] = json!("reference");
    item["provenance"] = json!("existing");
    if !collection {
        if !matches!(unit, Unit::Work(_)) {
            return Err(unsupported(
                "Choose existing Works here; Collection grouping is configured separately.",
            ));
        }
        item["media"] = profile.get("kind").cloned().unwrap_or(json!("mixed"));
        item["existingWork"] = target.clone();
        return Ok(());
    }
    let mut children = match row.get("hierarchy") {
        None | Some(Value::Null) => Vec::new(),
        Some(tree) => tree["children"].as_array().ok_or_else(damaged)?.clone(),
    };
    if objects(row)?
        .iter()
        .any(|v| v["existingCollection"]["id"] == target["id"])
        || children.iter().any(|v| v["id"] == target["id"])
    {
        return Err(invalid("This grouping is already included."));
    }
    children.push(target.clone());
    item["existingCollection"] = target.clone();
    item["media"] = json!("mixed");
    row["arrangement"] = json!("collection");
    row["arrangementConfirmed"] = json!(row["entry"]["intent"] != "work");
    if !row["settings"].is_object() {
        return Err(damaged());
    }
    row["settings"]["structure"] =
        json!({"collectionType":"volume","order":"intake","cover":"first_eligible_image"});
    row["hierarchy"] = json!({"children":children,"state":"draft"});
    Ok(())
}
