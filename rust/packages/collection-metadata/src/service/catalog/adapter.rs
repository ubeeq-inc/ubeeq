use super::*;

/// Supply an authorized, fresh, metadata-only observation. The reader must
/// bind the account to the actor and scope and verify the remote subject.
/// A missing folder is distinct from an unavailable provider. Never load
/// folder contents, publish metadata or silently substitute cached inventory.
pub trait FreshRead {
    fn folder(&mut self, account: &Authorized<'_>, remote_id: &str) -> Result<Option<Value>>;
}

pub fn native_capabilities() -> Value {
    let writable = json!({"readable":true,"writable":true,"clearable":true});
    json!({"revision":"native-metadata-v1","fields":{
        "title":{"readable":true,"writable":true,"clearable":false},
        "description":writable,"cover":writable},"automatic":true,"freshnessMs":0,
        "conditionalWrite":true,"emptyCreation":false})
}

pub fn platform_capabilities() -> Value {
    let read = json!({"readable":true,"writable":false,"clearable":false});
    json!({"revision":"platform-read-only-metadata-v1","fields":{
        "title":read,"description":read,"cover":{"readable":false,"writable":false,"clearable":false}},
        "automatic":false,"reason":"This adapter supports requested metadata observations. Automatic observation and destination metadata writes are not installed.",
        "freshnessMs":0,"conditionalWrite":false,"emptyCreation":false})
}

const WEBSITE: &str = "The installed website publisher cannot yet isolate collection metadata from draft content. Metadata publishing is unavailable.";

enum Adapter<'a> {
    Native,
    Website,
    Platform(Authorized<'a>),
}
impl Adapter<'_> {
    fn capabilities(&self) -> Value {
        match self {
            Self::Native => native_capabilities(),
            Self::Platform(_) => platform_capabilities(),
            Self::Website => unavailable_capabilities(WEBSITE),
        }
    }
}

impl Directory {
    fn resolve(&self, c: &Value, actor: &str, ep: &Value) -> Result<Adapter<'_>> {
        self.collection(c)?;
        if actor.is_empty() {
            return Err(denied());
        }
        let cid = string(&c["collectionId"])?;
        let identity = string(&ep["identity"])?;
        match ep["kind"].as_str() {
            Some("native-publication") => {
                let destination = string(&ep["platform"])?;
                let valid = self.publications.iter().any(|p| {
                    self.in_scope(p)
                        && p["collectionId"] == cid
                        && p["destination"] == destination
                        && p.get("creatorId").is_none_or(|v| *v == self.creator)
                });
                if !valid
                    || identity != publication_identity(&self.tenant, cid, destination)
                    || ep.get("remoteCollectionId").is_some_and(|v| v != cid)
                {
                    return Err(Error::new(
                        "permission_denied",
                        "Configure the native publication before managing its metadata.",
                    ));
                }
                Ok(Adapter::Native)
            }
            Some("website") => {
                if websites(c)?.iter().any(|link| {
                    link["destinationId"].as_str().is_some_and(|v| {
                        !v.is_empty()
                            && identity == website_identity(&self.tenant, v)
                            && ep.get("remoteCollectionId").is_none_or(|r| r == v)
                    })
                }) {
                    Ok(Adapter::Website)
                } else {
                    Err(Error::new(
                        "permission_denied",
                        "This website gallery is no longer connected.",
                    ))
                }
            }
            Some("platform") => {
                let account =
                    self.authorize(actor, ep["accountId"].as_str().unwrap_or_default())?;
                let remote = string(&ep["remoteCollectionId"])?;
                if account.platform != ep["platform"]
                    || account.remote != ep["remoteAccountId"]
                    || identity
                        != import::platform_identity(account.platform, account.remote, remote)
                {
                    return Err(Error::new(
                        "permission_denied",
                        "The remote collection identity changed.",
                    ));
                }
                Ok(Adapter::Platform(account))
            }
            _ => Err(denied()),
        }
    }

    /// Resolve capabilities locally, without reading any remote object.
    pub fn capabilities(&self, c: &Value, actor: &str, ep: &Value) -> Result<Value> {
        Ok(self.resolve(c, actor, ep)?.capabilities())
    }

    pub fn observe(
        &self,
        ctx: &mut impl Context,
        reader: &mut impl FreshRead,
        c: &Value,
        state: &Value,
        actor: &str,
        ep: &Value,
    ) -> Result<Observation> {
        let adapter = self.resolve(c, actor, ep)?;
        let identity = string(&ep["identity"])?;
        let capabilities = adapter.capabilities();
        let snapshot = match adapter {
            Adapter::Native => {
                let published = &state["published"][identity];
                let values = if !published["values"].is_null() {
                    published["values"].clone()
                } else if !c["publicMetadata"].is_null() {
                    c["publicMetadata"].clone()
                } else {
                    native_metadata(c)
                };
                let version = published["nativeRevision"]
                    .as_u64()
                    .unwrap_or_else(|| revision(c))
                    .to_string();
                metadata_snapshot(ctx, identity, &cells_from_values(&values), Some(&version))?
            }
            Adapter::Website => {
                let unavailable = json!({"available":false,"reason":WEBSITE});
                metadata_snapshot(
                    ctx,
                    identity,
                    &json!({"title":unavailable,"description":unavailable,"cover":unavailable}),
                    None,
                )?
            }
            Adapter::Platform(account) => {
                let remote = read_folder(reader, &account, string(&ep["remoteCollectionId"])?)?;
                remote_snapshot(ctx, identity, &remote["rawMetadata"])?
            }
        };
        Ok(Observation {
            snapshot,
            capabilities,
        })
    }
}

pub(super) fn read_folder(
    reader: &mut impl FreshRead,
    account: &Authorized<'_>,
    id: &str,
) -> Result<Value> {
    let remote=reader.folder(account,id)?
        .ok_or_else(||Error::new("route_paused","This platform collection is missing or unreadable. Reconnect or repair the relationship."))?;
    if remote["externalCollectionId"] != id
        || remote
            .get("externalAccountId")
            .is_some_and(|v| v != account.id())
        || remote
            .get("remoteAccountId")
            .is_some_and(|v| v != account.remote_account())
    {
        return Err(denied());
    }
    Ok(remote)
}
pub(super) fn remote_snapshot(
    ctx: &mut impl Context,
    identity: &str,
    raw: &Value,
) -> Result<Value> {
    let title = match raw["name"].as_str() {
        Some(name) => json!({"available":true,"value":name}),
        None => json!({"available":false,"reason":"The platform did not return a readable title."}),
    };
    let description = match raw.get("description") {
        Some(v) if v.is_string() || v.is_null() => json!({"available":true,"value":v}),
        _ => {
            json!({"available":false,"reason":"The platform did not return a readable description."})
        }
    };
    let mut cells = json!({"title":title,"description":description,
        "cover":{"available":false,"reason":"Cover references are unavailable in the installed platform adapter."}});
    let raw_fields = cells.clone();
    if let Some(text) = cells["description"]["value"].as_str() {
        cells["description"]["value"] = json!(description_to_plain_text(text));
    }
    let mut snapshot = metadata_snapshot(ctx, identity, &cells, None)?;
    snapshot["rawFields"] = raw_fields;
    Ok(snapshot)
}
