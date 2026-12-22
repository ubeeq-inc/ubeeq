//! Sign a short-lived, scoped review of server-observed metadata. A
//! preview never imports content, creates a collection or changes a route.
//! Verification is local. The host owns all secret and account access.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as URL};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use ubeeq_profile_content::trim;

const TTL_MS: i64 = 240_000;
const MAX_TOKEN: usize = 512 * 1024;
const PURPOSE: &str = "collection-metadata-import-v1";

/// Resolve an actual gallery from the current account assignment. Use
/// the same lookup at preview and import. Do not accept a client-supplied
/// endpoint or account URL. Recheck these records in the final transaction.
pub trait Source: Host {
    fn gallery(&self, actor: &str, account_id: &str, gallery_id: &str) -> Result<Value>;
}

pub fn platform_identity(platform: &str, remote_account: &str, remote_collection: &str) -> String {
    format!(
        "platform:{}",
        metadata_hash(&json!([platform, remote_account, remote_collection]))
    )
}

fn authorized(host: &impl Host, actor: &str) -> Result<()> {
    if !host.enabled() {
        return Err(Error::new(
            "unsupported_field",
            "Collection metadata management is not enabled.",
        ));
    }
    if actor.is_empty()
        || host.creator().is_empty()
        || host.tenant().is_empty()
        || host.cell().is_empty()
        || !host.can_manage(actor)
    {
        return Err(denied());
    }
    Ok(())
}
fn resolve(host: &impl Source, actor: &str, account: &str, gallery: &str) -> Result<Value> {
    let missing = || {
        Error::new(
            "permission_denied",
            "Choose an authorized platform collection.",
        )
    };
    if account.is_empty() || gallery.is_empty() {
        return Err(missing());
    }
    let ep = host.gallery(actor, account, gallery)?;
    let identity = platform_identity(
        string(&ep["platform"])?,
        string(&ep["remoteAccountId"])?,
        string(&ep["remoteCollectionId"])?,
    );
    if ep["kind"] != "platform" || ep["accountId"] != account || ep["identity"] != identity {
        return Err(missing());
    }
    Ok(ep)
}

fn refresh() -> Error {
    Error::invalid("Refresh the import preview before saving.")
}
fn expired() -> Error {
    Error::new(
        "stale_revision",
        "The import preview expired. Refresh before saving.",
    )
}
fn signer(secret: &[u8]) -> Result<Hmac<Sha256>> {
    let missing = || {
        Error::new(
            "unsupported_field",
            "Signed collection import previews require a configured server secret.",
        )
    };
    if secret.is_empty() {
        return Err(missing());
    }
    Hmac::new_from_slice(secret).map_err(|_| missing())
}
fn sign(payload: &Value, secret: &[u8]) -> Result<String> {
    let mut mac = signer(secret)?;
    let data = URL.encode(serde_json::to_vec(payload).map_err(|_| refresh())?);
    mac.update(data.as_bytes());
    let token = format!("{}.{}", data, URL.encode(mac.finalize().into_bytes()));
    if token.len() > MAX_TOKEN {
        return Err(Error::invalid(
            "This metadata preview is too large to save.",
        ));
    }
    Ok(token)
}
fn verify(host: &impl Host, actor: &str, token: &str, secret: &[u8]) -> Result<Value> {
    let mut mac = signer(secret)?;
    if token.len() > MAX_TOKEN {
        return Err(refresh());
    }
    let (data, signature) = token.split_once('.').ok_or_else(refresh)?;
    if signature.len() != 43 {
        return Err(refresh());
    }
    mac.update(data.as_bytes());
    mac.verify_slice(&URL.decode(signature).map_err(|_| refresh())?)
        .map_err(|_| refresh())?;
    let payload: Value =
        serde_json::from_slice(&URL.decode(data).map_err(|_| refresh())?).map_err(|_| refresh())?;
    let now = requests::now_ms(host)?;
    let until = payload["expiresAt"].as_i64().ok_or_else(expired)?;
    if payload["purpose"] != PURPOSE
        || payload["tenantId"] != host.tenant()
        || payload["cellId"] != host.cell()
        || payload["actor"] != actor
        || payload["creatorId"] != host.creator()
        || until < now
        || until > now + TTL_MS
    {
        return Err(expired());
    }
    Ok(payload)
}

/// Supply a dedicated server-side key. Only read the assigned endpoint.
/// The returned token contains private plaintext and must never be logged.
pub fn preview(host: &mut impl Source, actor: &str, body: &Value, secret: &[u8]) -> Result<Value> {
    authorized(host, actor)?;
    let account = body["accountId"].as_str().unwrap_or_default();
    let gallery = body["galleryId"].as_str().unwrap_or_default();
    let ep = resolve(host, actor, account, gallery)?;
    signer(secret)?;
    let c = json!({"tenantId":host.tenant(),"creatorId":host.creator(),"collectionId":"import-preview"});
    let observation = host.read(&c, &empty_state(), actor, &ep)?;
    state::validate_observation(&ep, &observation)?;
    let payload = json!({"purpose":PURPOSE,"tenantId":host.tenant(),"cellId":host.cell(),"actor":actor,"creatorId":host.creator(),
        "endpoint":ep,"galleryId":gallery,"snapshot":observation.snapshot,"expiresAt":requests::now_ms(host)?+TTL_MS});
    Ok(
        json!({"endpoint":ep,"snapshot":observation.snapshot,"capabilities":observation.capabilities,"reviewToken":sign(&payload,secret)?}),
    )
}

fn slug(title: &str, id: &str) -> String {
    let mut slug = String::new();
    let mut split = false;
    for ch in title.to_lowercase().chars() {
        if !ch.is_ascii_alphanumeric() {
            split = true;
            continue;
        }
        if split && !slug.is_empty() {
            slug.push('-')
        }
        slug.push(ch);
        split = false
    }
    if slug.is_empty() {
        slug.push_str("collection")
    }
    format!("{}-{}", slug, &id[..8])
}
fn draft(host: &impl Host, id: &str, title: &str) -> Value {
    let now = host.now();
    json!({"collectionId":id,"tenantId":host.tenant(),"creatorId":host.creator(),"type":"collection",
        "title":title,"slug":slug(title,id),"slugHistory":[],"status":"draft","managementState":"active",
        "publicationHistoryAt":now,"visibility":"private","revision":0,"metadataRevision":0,"createdAt":now,"updatedAt":now})
}

struct Selection<'a> {
    title: &'a str,
    fields: Vec<Field>,
    policy: &'a str,
    managed: bool,
    from_snapshot: bool,
}
impl<'a> Selection<'a> {
    fn new(body: &'a Value, snapshot: &'a Value) -> Result<Self> {
        let fields = selected_fields(&body["fields"])?;
        let remote = &snapshot["fields"]["title"];
        let title = body["title"]
            .as_str()
            .map(trim)
            .or_else(|| {
                if remote["available"] == true {
                    remote["value"].as_str()
                } else {
                    None
                }
            })
            .filter(|v| !v.is_empty())
            .ok_or_else(|| Error::invalid("Enter a native collection title."))?;
        let policy = if body["policy"].is_null() {
            "APPROVAL_REQUIRED"
        } else {
            body["policy"].as_str().unwrap_or_default()
        };
        Ok(Self {
            title,
            fields,
            policy,
            managed: body["keepManaged"] == true,
            from_snapshot: !body["title"].is_string(),
        })
    }
    fn patch(&self, review: &Value, live: &Observation) -> Result<Value> {
        let fresh = &live.snapshot;
        let caps = &live.capabilities;
        if !matches!(
            self.policy,
            "ON_REQUEST" | "APPROVAL_REQUIRED" | "AUTOMATIC"
        ) || self.policy == "AUTOMATIC" && caps["automatic"] != true
        {
            return Err(Error::new(
                "unsupported_field",
                "Choose an incoming policy supported by this adapter.",
            ));
        }
        if self.managed
            && self.fields.contains(&Field::Title)
            && field_hash(Field::Title, &json!(self.title)) != review["hashes"]["title"]
        {
            return Err(Error::invalid(
                "Use the reviewed platform title, or leave title managed here.",
            ));
        }
        let mut patch = json!({"title":self.title});
        let implicit = self.from_snapshot && !self.fields.contains(&Field::Title);
        for &field in self.fields.iter().chain(implicit.then_some(&Field::Title)) {
            let f = field.name();
            let cell = &review["fields"][f];
            if cell["available"] != true || fresh["fields"][f]["available"] != true {
                return Err(Error::new(
                    "unavailable_value",
                    format!("{f} is unavailable in this import preview."),
                ));
            }
            if caps["fields"][f]["readable"] != true {
                return Err(Error::new(
                    "unsupported_field",
                    format!("{f} is not readable by this adapter."),
                ));
            }
            if fresh["hashes"][f] != review["hashes"][f]
                || field_hash(field, &cell["value"]) != review["hashes"][f]
            {
                return Err(Error::new(
                    "stale_revision",
                    "Platform metadata changed. Refresh the import preview.",
                ));
            }
            if field != Field::Title {
                patch[f] = cell["value"].clone()
            }
        }
        if let Some(text) = patch["description"].as_str() {
            patch["description"] = json!(plain_description_to_rich_text(text));
        }
        Ok(patch)
    }
}

fn identity(host: &impl Host, key: &str) -> String {
    metadata_hash(&json!([
        host.tenant(),
        host.creator(),
        "metadata-import",
        key
    ]))[..32]
        .to_owned()
}

/// Resolve the deterministic key before reading the current collection
/// and state. Never send this body, token or signing key to a worker.
pub struct Request<'a> {
    body: &'a Value,
    key: &'a str,
    hash: String,
}
impl<'a> Request<'a> {
    pub fn parse(header: Option<&'a str>, body: &'a Value) -> Result<Self> {
        let key = requests::key(header, body)?;
        Ok(Self {
            key,
            body,
            hash: metadata_hash(body),
        })
    }

    pub fn collection_id(&self, host: &impl Host) -> String {
        identity(host, self.key)
    }

    /// A replay returns the current authorized collection without another
    /// remote read or graph change. New writes require absence checks on
    /// both records, a graph revision check and permission conditions.
    pub fn decide(
        &self,
        host: &mut impl Source,
        actor: &str,
        existing: Option<&Value>,
        saved: &Value,
        graph: &Value,
        secret: &[u8],
    ) -> Result<requests::Decision> {
        authorized(host, actor)?;
        let collection_id = self.collection_id(host);
        if let Some(c) = existing {
            requests::require(host, c, actor)?;
            if c["collectionId"] != collection_id {
                return Err(denied());
            }
            let conflict = || Error::invalid("This import key was used for another command.");
            let receipt = requests::find(saved, self.key)?.ok_or_else(conflict)?;
            requests::receipt(receipt, actor)?;
            if receipt["hash"] != self.hash {
                return Err(conflict());
            }
            return Ok(requests::Decision::Replay { result_id: None });
        }
        if *saved != empty_state() {
            return Err(invalid_record());
        }
        let token = self.body["reviewToken"].as_str().unwrap_or_default();
        let payload = verify(host, actor, token, secret)?;
        let ep = &payload["endpoint"];
        let review = &payload["snapshot"];
        let selected = Selection::new(self.body, review)?;
        let c = draft(host, &collection_id, selected.title);
        let current = resolve(
            host,
            actor,
            string(&ep["accountId"])?,
            string(&payload["galleryId"])?,
        )?;
        if current["identity"] != ep["identity"]
            || ep["kind"] != "platform"
            || review["endpointIdentity"] != ep["identity"]
        {
            return Err(expired());
        }
        let observation = host.read(&c, saved, actor, &current)?;
        state::validate_observation(&current, &observation)?;
        let patch = selected.patch(review, &observation)?;
        let fresh = &observation.snapshot;
        if id(review)? == id(fresh)? && review != fresh {
            return Err(invalid_record());
        }
        let c = apply_native_metadata(&c, &patch, &host.now())?;
        let mut editor = Editor::start(host, &c, saved, graph, actor)?;
        let conn_id = editor.host.create_id();
        let now = editor.host.now();
        let fields: Vec<_> = selected.fields.iter().map(|f| f.name()).collect();
        let mut connection = json!({"id":conn_id,"endpoint":ep,"role":"RELATED","revision":1,"lifecycle":"ACTIVE",
            "fields":[],"overrides":{},"baseline":{},"actorId":actor,"createdAt":now,
            "latestSnapshotId":fresh["id"],"activated":selected.managed,"rejected":{}});
        if selected.managed {
            connection["role"] = json!("SOURCE");
            connection["fields"] = json!(fields);
            connection["policy"] = json!(selected.policy);
            for &key in &fields {
                connection["baseline"][key] = json!({"snapshotId":fresh["id"],"hash":fresh["hashes"][key],
                    "value":fresh["fields"][key]["value"]});
            }
        }
        state::validate_connection(&connection)?;
        editor.graph = Some(editor.reserve(&c, &connection)?);
        let state = &mut editor.state;
        state["revision"] = json!(1);
        state["initialized"] = json!(true);
        state["legacyMigrated"] = json!(true);
        state["snapshots"] = json!([review, fresh]);
        state["connections"] = json!([connection]);
        state["provenance"] = json!([{"id":editor.host.create_id(),"endpoint":ep,"importedAt":now,"fields":fields,"snapshotId":review["id"],"actorId":actor}]);
        state["commands"] = json!([{"id":self.key,"hash":self.hash,"actorId":actor}]);
        editor.audit(&c, actor, "metadata.imported", Some(&conn_id), None, None)?;
        let plan = editor.finish(Some(c), None)?;
        Ok(requests::Decision::Commit(Box::new(plan)))
    }
}
