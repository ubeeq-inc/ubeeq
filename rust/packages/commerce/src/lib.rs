//! Transactional part of CommerceService.myAccess. The host authenticates the
//! member and refreshes dynamic collection contents before opening the write.
#![forbid(unsafe_code)]
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
#[cfg(feature = "access")]
use time::{Date, Month};
use time::{OffsetDateTime, macros::format_description};
use uuid::Uuid;
#[cfg(feature = "access")]
pub mod contents;
#[cfg(feature = "access")]
mod gift;
#[cfg(feature = "access")]
mod history;
#[cfg(feature = "access")]
pub use history::history;
pub mod capture;
mod delivery;
#[cfg(feature = "access")]
pub mod discord;
pub mod mail;
pub mod member;
#[cfg(feature = "access")]
pub mod package;
#[cfg(feature = "access")]
pub mod queue;
#[cfg(feature = "access")]
pub mod refresh;
pub mod webhook;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    AuthenticationRequired,
    AccountInactive,
    StandardSignInRequired,
    IdentityMigrationRequired,
    PasswordRecoveryRequired,
    InvalidCredentials,
    PasswordRequirements,
    PasswordAlreadySet,
    PasswordSetupRequired,
    FreshSignInRequired,
    RateLimited,
    AccountUnavailable,
    CustomerErased,
    IdentityConflict,
    InvalidEmail,
    InvalidRecord,
    StaleRevision,
    InvalidAsset,
    CollectionUnavailable,
    WorkUnavailable,
    ImageUnavailable,
    StaleCollection,
    StaleWork,
    ForeignScope,
    Storage,
}
pub type Result<T> = std::result::Result<T, Error>;

/// One deployment, consistent reads and read-your-writes. The caller must
/// roll back on any error, including conflicts on unique keys.
pub trait Transaction {
    fn deployment(&self) -> &str;
    fn get(&self, kind: &str, id: &str) -> Result<Option<V>>;
    fn list(&self, kind: &str) -> Result<Vec<V>>;
    fn insert(&self, kind: &str, row: &V, unique: Option<&str>) -> Result<()>;
    fn update(&self, kind: &str, row: &V) -> Result<()>;
    /// Read the exact stored connection within the checkout transaction.
    fn checkout_connection(&self, _id: &str) -> Result<Option<V>> {
        Err(Error::Storage)
    }
    /// Reserve both the customer request and the provider reference atomically.
    fn insert_checkout(&self, _row: &V, _request: &str, _reference: &str) -> Result<()> {
        Err(Error::Storage)
    }
    /// Record merchant verification from a payment in this transaction.
    /// Stores that cannot participate must fail closed.
    fn record_verified_payment(&self, _payment: &V) -> Result<()> {
        Err(Error::Storage)
    }
}

fn string(v: &V) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidRecord)
}
fn array(v: &V) -> Result<&[V]> {
    v.as_array().map(Vec::as_slice).ok_or(Error::InvalidRecord)
}
fn key(parts: V) -> String {
    digest(parts.to_string().as_bytes())
}
fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn stamp(at: OffsetDateTime) -> Result<String> {
    at.to_offset(time::UtcOffset::UTC)
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .map_err(|_| Error::InvalidRecord)
}
fn base(scope: &V, id: &str, now: &str) -> V {
    json!({"deploymentId":scope["deploymentId"],"ownerId":scope["ownerId"],"environment":scope["environment"],"id":id,"createdAt":now,"updatedAt":now})
}
fn extend(mut row: V, fields: V) -> V {
    row.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    row
}
fn same(a: &V, b: &V) -> bool {
    ["deploymentId", "ownerId", "environment"]
        .iter()
        .all(|k| a[*k] == b[*k])
}

fn customer(tx: &impl Transaction, subject: &str, now: &str) -> Result<V> {
    if subject.is_empty() {
        return Err(Error::AuthenticationRequired);
    }
    let id = key(json!(["customer", subject]));
    if let Some(row) = tx.get("customer", &id)? {
        if !row["erasedAt"].is_null() {
            return Err(Error::CustomerErased);
        }
        if row["subjectId"] != subject
            || row["ownerId"] != id
            || row["environment"] != "live"
            || row["deploymentId"] != tx.deployment()
        {
            return Err(Error::ForeignScope);
        }
        return Ok(row);
    }
    let scope = json!({"deploymentId":tx.deployment(),"ownerId":id,"environment":"live"});
    let row = extend(
        base(&scope, &id, now),
        json!({"subjectId":subject,"verifiedEmails":[]}),
    );
    tx.insert(
        "customer",
        &row,
        Some(&key(json!(["customer-subject", subject]))),
    )?;
    Ok(row)
}

fn validate_email(verified_email: &str) -> Result<()> {
    let (local, domain) = verified_email.split_once('@').ok_or(Error::InvalidEmail)?;
    if local.is_empty()
        || domain.contains('@')
        || verified_email.encode_utf16().count() > 254
        || verified_email
            .chars()
            .any(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
        || !domain
            .match_indices('.')
            .any(|(i, _)| i > 0 && i + 1 < domain.len())
    {
        return Err(Error::InvalidEmail);
    }
    Ok(())
}

/// Bind an already verified association from the member service. The host
/// must authenticate the account, check the current profile, and validate
/// ownership of the email and Commerce subject before calling this method.
pub fn attach_account_customer(
    tx: &impl Transaction,
    subject: &str,
    user: &str,
    verified_email: &str,
    at: OffsetDateTime,
) -> Result<()> {
    if user.is_empty() {
        return Err(Error::AuthenticationRequired);
    }
    validate_email(verified_email)?;
    let mut row = customer(tx, subject, &stamp(at)?)?;
    if !row["accountUserId"].is_null() && row["accountUserId"] != user {
        return Err(Error::IdentityConflict);
    }
    row["accountUserId"] = json!(user);
    let emails = row["verifiedEmails"]
        .as_array_mut()
        .ok_or(Error::InvalidRecord)?;
    let normalized = json!(verified_email.to_lowercase());
    if !emails.contains(&normalized) {
        emails.push(normalized);
    }
    tx.update("customer", &row)
}

#[cfg(feature = "access")]
fn claim_pending(tx: &impl Transaction, member: &V, at: OffsetDateTime, now: &str) -> Result<()> {
    let emails = array(&member["verifiedEmails"])?;
    for gift in tx.list("gift")? {
        if gift["state"] == "pending"
            && gift["recipientEmail"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            && emails.contains(&gift["recipientEmail"])
        {
            gift::claim(tx, member, gift, at, now)?;
        }
    }
    Ok(())
}

/// Use the resolved Commerce subject, never a client-supplied user ID.
/// Only return the result after the enclosing transaction commits.
#[cfg(feature = "access")]
pub fn my_access(tx: &impl Transaction, subject: &str, at: OffsetDateTime) -> Result<V> {
    let now = stamp(at)?;
    let member = customer(tx, subject, &now)?;
    claim_pending(tx, &member, at, &now)?;
    let mut ids = std::collections::HashSet::new();
    let mut grants = vec![];
    for grant in tx.list("entitlement")? {
        if grant["customerId"] != member["id"] || !active(&grant, &now)? {
            continue;
        }
        if grant["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        for id in array(&grant["assetIds"])? {
            ids.insert((
                string(id)?.to_owned(),
                string(&grant["ownerId"])?.to_owned(),
                string(&grant["environment"])?.to_owned(),
            ));
        }
        grants.push(grant);
    }
    let mut assets = vec![];
    for mut asset in tx.list("asset")? {
        if asset["deploymentId"] == tx.deployment()
            && ids.contains(&(
                string(&asset["id"])?.to_owned(),
                string(&asset["ownerId"])?.to_owned(),
                string(&asset["environment"])?.to_owned(),
            ))
        {
            let obj = asset.as_object_mut().ok_or(Error::InvalidRecord)?;
            obj.remove("source");
            obj.remove("objectId");
            assets.push(asset);
        }
    }
    Ok(json!({"entitlements":grants,"assets":assets}))
}

#[cfg(feature = "access")]
fn active(grant: &V, now: &str) -> Result<bool> {
    Ok(grant["state"] == "active"
        && string(&grant["startsAt"])? <= now
        && (grant["endsAt"].is_null() || string(&grant["endsAt"])? > now))
}

#[cfg(feature = "access")]
pub mod settlement;

pub mod creation;
#[cfg(feature = "access")]
pub mod mapping;
#[cfg(feature = "access")]
pub mod reconciliation;
pub mod storefront;

#[cfg(feature = "access")]
pub mod management;
