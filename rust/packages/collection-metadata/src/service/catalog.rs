//! Current collection endpoints and read-only observations.
//!
//! Supply a trusted, scoped directory from the host's current transaction.
//! Reject a cross-scope record before returning a view. Only pass the
//! necessary projections, never bearer tokens or other account secrets.
use super::*;
mod adapter;
pub use adapter::{FreshRead, native_capabilities, platform_capabilities};
pub mod gallery;
pub mod review;

/// Group a projected profile with *all* current Creator assignments and
/// the scoped gallery inventory. An absent assignment list means that
/// the retained account uses the original owner or primary Creator fields.
#[derive(Default)]
pub struct Account {
    pub profile: Value,
    pub assignments: Vec<Value>,
    pub galleries: Vec<Value>,
}

/// Scope the directory to the caller's authenticated, authorized Creator.
/// All account and publication rows must come from the same home cell.
pub struct Directory {
    pub tenant: String,
    pub creator: String,
    pub cell: String,
    pub accounts: Vec<Account>,
    pub publications: Vec<Value>,
}

/// Only exposes the stable identifiers needed by a scoped metadata reader.
pub struct Authorized<'a> {
    account: &'a Account,
    id: &'a str,
    platform: &'a str,
    remote: &'a str,
    username: Option<&'a str>,
}
impl Authorized<'_> {
    pub fn id(&self) -> &str {
        self.id
    }
    pub fn platform(&self) -> &str {
        self.platform
    }
    pub fn remote_account(&self) -> &str {
        self.remote
    }
    pub fn username(&self) -> Option<&str> {
        self.username
    }
}

fn missing_gallery() -> Error {
    Error::new(
        "permission_denied",
        "Choose an authorized platform collection.",
    )
}
fn reconnect() -> Error {
    Error::new(
        "permission_denied",
        "Reconnect an account you control before using this collection.",
    )
}
fn available(v: &Value) -> bool {
    v["availability"] != "removed" && v["syncStatus"] != "missing" && v["deletedAt"].is_null()
}
fn unique<'a>(mut rows: impl Iterator<Item = &'a Value>) -> Result<Option<&'a Value>> {
    let row = rows.next();
    if rows.next().is_some() {
        return Err(invalid_record());
    }
    Ok(row)
}

pub fn publication_identity(tenant: &str, collection: &str, destination: &str) -> String {
    format!("publication:{tenant}:{destination}:{collection}")
}
fn website_identity(tenant: &str, destination: &str) -> String {
    format!("website:{tenant}:{destination}")
}
fn websites(c: &Value) -> Result<&[Value]> {
    if c["websiteConnections"].is_null() {
        Ok(&[])
    } else {
        rows(c, "websiteConnections")
    }
}

impl Directory {
    fn in_scope(&self, value: &Value) -> bool {
        !self.tenant.is_empty()
            && !self.cell.is_empty()
            && !self.creator.is_empty()
            && value.get("tenantId").is_none_or(|t| *t == self.tenant)
            && value.get("cellId").is_none_or(|c| *c == self.cell)
    }
    fn collection(&self, c: &Value) -> Result<()> {
        if !self.in_scope(c)
            || c["tenantId"] != self.tenant
            || c["creatorId"] != self.creator
            || c["status"] == "deleted"
        {
            return Err(denied());
        }
        string(&c["collectionId"])?;
        Ok(())
    }
    fn account(&self, account_id: &str) -> Result<Option<&Account>> {
        if account_id.is_empty() {
            return Err(reconnect());
        }
        let mut accounts = self
            .accounts
            .iter()
            .filter(|a| a.profile["externalAccountId"] == account_id);
        let result = accounts.next();
        if accounts.next().is_some() {
            return Err(invalid_record());
        }
        if let Some(a) = result
            && (!self.in_scope(&a.profile)
                || a.assignments.iter().chain(&a.galleries).any(|row| {
                    !self.in_scope(row)
                        || row
                            .get("externalAccountId")
                            .is_some_and(|id| id != account_id)
                }))
        {
            return Err(denied());
        }
        Ok(result)
    }

    pub fn authorize(&self, actor: &str, account_id: &str) -> Result<Authorized<'_>> {
        let account = self.account(account_id)?.ok_or_else(reconnect)?;
        let a = &account.profile;
        if actor.is_empty() || a["userId"] != actor || a["connectionStatus"] != "connected" {
            return Err(reconnect());
        }
        let assigned = if account.assignments.is_empty() {
            a["creatorIdentityId"] == self.creator || a["primaryCreatorIdentityId"] == self.creator
        } else {
            account
                .assignments
                .iter()
                .any(|v| v["creatorIdentityId"] == self.creator)
        };
        if !assigned {
            return Err(Error::new(
                "permission_denied",
                "This platform account is not assigned to this Creator.",
            ));
        }
        let remote = a["externalUserId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::new(
                    "unavailable_value",
                    "The platform account has no stable remote identity.",
                )
            })?;
        Ok(Authorized {
            account,
            id: string(&a["externalAccountId"])?,
            platform: string(&a["platform"])?,
            remote,
            username: a["externalUsername"].as_str(),
        })
    }

    /// Resolve an inventory ID for signed review and import. An API
    /// folder ID is a different identifier and cannot substitute for it.
    pub fn gallery(&self, actor: &str, account_id: &str, gallery_id: &str) -> Result<Value> {
        let auth = self.authorize(actor, account_id)?;
        let gallery = unique(
            auth.account
                .galleries
                .iter()
                .filter(|g| g["externalCollectionId"] == gallery_id),
        )?
        .filter(|g| available(g) && !gallery_id.is_empty())
        .ok_or_else(missing_gallery)?;
        auth.endpoint(gallery, false)
    }

    pub fn endpoints(&self, c: &Value, actor: &str) -> Result<Vec<Value>> {
        self.collection(c)?;
        if actor.is_empty() {
            return Err(denied());
        }
        let mut out = vec![];
        for account in &self.accounts {
            let auth = match self.authorize(actor, string(&account.profile["externalAccountId"])?) {
                Ok(authorized) => authorized,
                Err(e) if matches!(e.code, "permission_denied" | "unavailable_value") => continue,
                Err(e) => return Err(e),
            };
            for item in account.galleries.iter().filter(|g| available(g)) {
                out.push(auth.endpoint(item, true)?)
            }
        }
        let cid = string(&c["collectionId"])?;
        for p in self
            .publications
            .iter()
            .filter(|p| p["collectionId"] == cid)
        {
            if !self.in_scope(p)
                || p.get("creatorId")
                    .is_some_and(|owner| *owner != self.creator)
            {
                return Err(denied());
            }
            let platform = string(&p["destination"])?;
            out.push(json!({"kind":"native-publication","identity":publication_identity(&self.tenant,cid,platform),
                "platform":platform,"remoteCollectionId":cid,"title":c["title"]}));
        }
        for link in websites(c)? {
            let dest = string(&link["destinationId"])?;
            let title = link["label"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or("Website gallery");
            out.push(
                json!({"kind":"website","identity":website_identity(&self.tenant,dest),
               "platform":"website","remoteCollectionId":dest,"title":title}),
            );
        }
        Ok(out)
    }
}

impl Authorized<'_> {
    fn endpoint(&self, g: &Value, observed_url: bool) -> Result<Value> {
        let id = string(&g["externalCollectionExternalId"])?;
        let mut out = json!({"kind":"platform","identity":import::platform_identity(self.platform,self.remote,id),
            "platform":self.platform,"accountId":self.id,"remoteAccountId":self.remote,"remoteCollectionId":id});
        set_optional(&mut out, "title", g["name"].as_str());
        set_optional(&mut out, "accountLabel", self.username);
        if self.platform == "deviantart"
            && let Some(user) = self.username
        {
            let public_url = if observed_url {
                g["publicUrl"].as_str()
            } else {
                None
            };
            set_optional(
                &mut out,
                "url",
                gallery::url(user, id, public_url).as_deref(),
            );
        }
        Ok(out)
    }
}
