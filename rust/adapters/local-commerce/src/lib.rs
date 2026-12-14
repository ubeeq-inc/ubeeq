//! Adapter for the existing local Commerce schema. No schema creation,
//! or provider connections are needed.
#![forbid(unsafe_code)]
mod members;
pub use members::{
    SessionKeys, customer_profile, customer_subject, issue_local_session, resolve_auth,
    resolve_member, revoke_session,
};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::Value;
use time::OffsetDateTime;
use ubeeq_commerce::{Error, Result, Transaction};

struct Local<'a> {
    db: &'a Connection,
    deployment: &'a str,
    members: Option<&'a members::Cipher>,
}
fn storage(_: rusqlite::Error) -> Error {
    Error::Storage
}
fn text(row: &Value, field: &str) -> Result<String> {
    row[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::InvalidRecord)
}
impl Local<'_> {
    fn validate(&self, row: &Value) -> Result<()> {
        if row["deploymentId"] != self.deployment
            || !matches!(row["environment"].as_str(), Some("sandbox" | "live"))
        {
            return Err(Error::ForeignScope);
        }
        Ok(())
    }
    fn read(&self, kind: &str, id: Option<&str>) -> Result<Vec<Value>> {
        let mut query=self.db.prepare("SELECT id,owner,environment,payload FROM commerce_records WHERE deployment=?1 AND kind=?2 AND (?3 IS NULL OR id=?3) ORDER BY id").map_err(storage)?;
        let mut rows = query
            .query(params![self.deployment, kind, id])
            .map_err(storage)?;
        let mut result = vec![];
        while let Some(raw) = rows.next().map_err(storage)? {
            let row: Value = serde_json::from_str(&raw.get::<_, String>(3).map_err(storage)?)
                .map_err(|_| Error::InvalidRecord)?;
            let row = self.decode(kind, row)?;
            self.validate(&row)?;
            for (index, field) in ["id", "ownerId", "environment"].iter().enumerate() {
                if text(&row, field)? != raw.get::<_, String>(index).map_err(storage)? {
                    return Err(Error::ForeignScope);
                }
            }
            result.push(row)
        }
        Ok(result)
    }
}
impl Transaction for Local<'_> {
    fn deployment(&self) -> &str {
        self.deployment
    }
    fn get(&self, kind: &str, id: &str) -> Result<Option<Value>> {
        Ok(self.read(kind, Some(id))?.pop())
    }
    fn list(&self, kind: &str) -> Result<Vec<Value>> {
        self.read(kind, None)
    }
    fn insert(&self, kind: &str, row: &Value, unique: Option<&str>) -> Result<()> {
        self.validate(row)?;
        let id = text(row, "id")?;
        self.db.execute("INSERT INTO commerce_records(deployment,kind,id,owner,environment,payload) VALUES(?,?,?,?,?,?)",params![self.deployment,kind,id,text(row,"ownerId")?,text(row,"environment")?,self.encode(kind,row)?]).map_err(storage)?;
        if let Some(key) = unique {
            self.db
                .execute(
                    "INSERT INTO commerce_uniques(deployment,kind,key,record_id) VALUES(?,?,?,?)",
                    params![self.deployment, kind, key, id],
                )
                .map_err(storage)?;
        }
        Ok(())
    }
    fn update(&self, kind: &str, row: &Value) -> Result<()> {
        self.validate(row)?;
        if self.db.execute("UPDATE commerce_records SET payload=? WHERE deployment=? AND kind=? AND id=? AND owner=? AND environment=?",params![self.encode(kind,row)?,self.deployment,kind,text(row,"id")?,text(row,"ownerId")?,text(row,"environment")?]).map_err(storage)? !=1{return Err(Error::ForeignScope)}
        Ok(())
    }
}

/// Run after authentication and optional dynamic collection refresh. The
/// subject is the resolved Commerce identity, not an HTTP parameter.
#[cfg(feature = "access")]
pub fn my_access(
    db: &mut Connection,
    deployment: &str,
    subject: &str,
    clock: impl FnOnce() -> OffsetDateTime,
) -> Result<Value> {
    atomic(db, deployment, |tx| {
        ubeeq_commerce::my_access(tx, subject, clock())
    })
}

/// Accept only current, verified member service associations.
pub fn attach_account_customer(
    db: &mut Connection,
    deployment: &str,
    subject: &str,
    user: &str,
    verified_email: &str,
    clock: impl FnOnce() -> OffsetDateTime,
) -> Result<()> {
    atomic(db, deployment, |tx| {
        ubeeq_commerce::attach_account_customer(tx, subject, user, verified_email, clock())
    })
}
fn atomic<T>(
    db: &mut Connection,
    deployment: &str,
    operation: impl FnOnce(&Local<'_>) -> Result<T>,
) -> Result<T> {
    if deployment.is_empty() {
        return Err(Error::ForeignScope);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let result = operation(&Local {
        db: &tx,
        members: None,
        deployment,
    })?;
    tx.commit().map_err(storage)?;
    Ok(result)
}

/// Storage and policy callbacks must use the supplied deployment, owner and
/// environment. The guard is held until the prepared version commits or fails.
#[cfg(feature = "access")]
pub trait CollectionSource {
    type Guard;
    fn lock(&mut self, scope: &Value) -> Result<Self::Guard>;
    fn assert_eligible(&mut self, current: &Value) -> Result<()>;
    fn prepare(&mut self, current: &Value) -> Result<Option<Value>>;
}

/// Match CommerceService.myAccess when a collection source is configured.
/// Preparation runs outside SQLite. A failed refresh is reported in its own
/// transaction before access is resolved against the last committed contents.
#[cfg(feature = "access")]
pub fn access_with_refresh(
    db: &mut Connection,
    deployment: &str,
    subject: &str,
    clock: impl Fn() -> OffsetDateTime,
    source: &mut impl CollectionSource,
) -> Result<Value> {
    use ubeeq_commerce::refresh;
    let offers = atomic(db, deployment, |tx| {
        refresh::candidates(tx, subject, clock())
    })?;
    for offer in offers {
        let mut refresh_one = || -> Result<()> {
            let _guard = source.lock(offer.row())?;
            let Some(current) = atomic(db, deployment, |tx| refresh::latest(tx, &offer))? else {
                return Ok(());
            };
            source.assert_eligible(current.row())?;
            let Some(prepared) = source.prepare(current.row())? else {
                return Ok(());
            };
            if prepared["revision"].is_string()
                && prepared["revision"] == current.row()["contentSourceRevision"]
            {
                return Ok(());
            }
            atomic(db, deployment, |tx| {
                refresh::apply(tx, &current, &prepared, clock())
            })
        };
        if refresh_one().is_err() {
            atomic(db, deployment, |tx| refresh::failed(tx, &offer, clock()))?;
        }
    }
    my_access(db, deployment, subject, clock)
}
pub mod identity;
pub use members::PasswordAccounts;

#[cfg(test)]
#[test]
fn feature_profile_preserves_expected_json_order() {
    let record = serde_json::json!({"z":1,"a":2});
    if cfg!(feature = "access") {
        assert_eq!(record.to_string(), r#"{"z":1,"a":2}"#);
    } else {
        assert_eq!(record.to_string(), r#"{"a":2,"z":1}"#);
    }
}
