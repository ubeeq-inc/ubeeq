//! Build the public binding for a proposed link from scoped records.
//! A candidate describes a selection only. It cannot establish that a
//! grant, publication, audience, or provider outcome is currently valid.
use super::{InvalidInput, Result, Value, destination_key, field, forum, gallery, identity, json};

/// The caller has resolved these three identities in one authorized cell.
/// Recheck the role, grant and assignments before revealing or using links.
pub struct Destinations<'a> {
    tenant: &'a str,
    creator: &'a str,
    collection: &'a str,
}

/// Only the five public identity fields and a canonical key can be
/// serialized. Private fields from a stored account are never copied.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Destination {
    binding: Value,
    key: String,
    url: Option<String>,
}

impl Destination {
    /// Normalize an existing binding without copying other record data.
    pub fn from_binding(raw: &Value) -> Result<Self> {
        let key = destination_key(raw)?;
        let binding = json!({
            "provider":raw["provider"], "accountId":raw["accountId"],
            "connectionId":raw["connectionId"],"targetId":raw["targetId"],
            "postType":raw["postType"]
        });
        Ok(Self {
            binding,
            key,
            url: None,
        })
    }

    pub fn binding(&self) -> &Value {
        &self.binding
    }
    pub fn key(&self) -> &str {
        &self.key
    }

    /// A canonical public gallery URL, never an authorization or upload URL.
    pub fn gallery_url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

fn or<'a>(raw: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    if raw[key].is_null() {
        Ok(default)
    } else {
        field(raw, key)
    }
}

impl<'a> Destinations<'a> {
    pub fn new(tenant: &'a str, creator: &'a str, collection: &'a str) -> Result<Self> {
        Ok(Self {
            tenant: identity(tenant)?,
            creator: identity(creator)?,
            collection: identity(collection)?,
        })
    }
    fn check(&self, row: &Value) -> Result<()> {
        if !row.is_object() || row.get("tenantId").is_some_and(|v| v != self.tenant) {
            return Err(InvalidInput);
        }
        Ok(())
    }

    /// Select the collection itself, under the provider set by the host.
    pub fn native(&self, provider: &str) -> Result<Destination> {
        Destination::from_binding(&json!({"provider":provider,"accountId":self.creator,
            "connectionId":format!("native:{}",self.creator),"targetId":self.collection,"postType":"collection"}))
    }

    /// The host must first verify edit access to the site and resolution of
    /// its named gallery to this unique hosting target in the same workspace.
    pub fn website(
        &self,
        workspace: &str,
        site: &str,
        gallery: &str,
        target: &Value,
    ) -> Result<Destination> {
        self.check(target)?;
        let id = field(target, "id")?;
        if target["workspaceId"] != identity(workspace)? || target["websiteId"] != identity(site)? {
            return Err(InvalidInput);
        }
        Destination::from_binding(
            &json!({"provider":"website","accountId":field(target,"accountId")?,
            "connectionId":or(target,"connectionId",id)?,"targetId":id,"postType":format!("gallery:{}",identity(gallery)?)}),
        )
    }

    /// Resolve the selected forum in the authorized Creator's installation.
    /// Check channel rights separately when executing an operation.
    pub fn forum(&self, id: &str, destination: &Value) -> Result<Destination> {
        self.check(destination)?;
        if destination["provider"] != "discord"
            || destination["channelType"] != 15
            || destination["creatorIdentityId"] != self.creator
            || destination["communityDestinationId"] != identity(id)?
        {
            return Err(InvalidInput);
        }
        Destination::from_binding(&forum::binding(destination)?)
    }

    /// Resolve an enabled source mapping. When a stored account is missing,
    /// the calling adapter supplies the original provider namespace. Such a
    /// selection has no verified public URL and confers no publishing rights.
    pub fn gallery(
        &self,
        mapping: &Value,
        provider: &str,
        account: Option<&Value>,
        album: Option<&Value>,
    ) -> Result<Destination> {
        self.check(mapping)?;
        if mapping["collectionId"] != self.collection
            || mapping["enabled"] != true
            || mapping["authority"] != "native"
            || mapping.get("creatorId").is_some_and(|c| c != self.creator)
        {
            return Err(InvalidInput);
        }
        let connection = field(mapping, "accountId")?;
        let target = field(mapping, "remoteGalleryId")?;
        for item in account.into_iter().chain(album) {
            self.check(item)?;
            if item["externalAccountId"] != connection
                || item.get("platform").is_some_and(|v| v != provider)
            {
                return Err(InvalidInput);
            }
        }
        if album.is_some_and(|v| v["externalCollectionExternalId"] != target) {
            return Err(InvalidInput);
        }
        let subject = match account {
            Some(row) if row["platform"] == provider => or(row, "externalUserId", connection)?,
            Some(_) => return Err(InvalidInput),
            None => connection,
        };
        let mut result =
            Destination::from_binding(&json!({"provider":provider,"accountId":subject,
           "connectionId":connection,"targetId":target,"postType":"gallery"}))?;
        if provider == "deviantart"
            && let (Some(account), Some(album)) = (account, album)
        {
            result.url = gallery::link(account, album, target);
        }
        Ok(result)
    }
}
