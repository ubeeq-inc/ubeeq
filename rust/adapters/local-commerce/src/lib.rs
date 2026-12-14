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

pub struct Local<'a> {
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
    fn checkout_connection(&self, id: &str) -> Result<Option<Value>> {
        if !self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM commerce_connections WHERE deployment=? AND id=? AND json_extract(payload,'$.state') != 'disconnected')",
                params![self.deployment, id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(storage)?
        {
            return Ok(None);
        }
        self.payment_connection(id).map(Some)
    }
    fn insert_checkout(&self, row: &Value, request: &str, reference: &str) -> Result<()> {
        self.insert("checkout", row, Some(request))?;
        self.db
            .execute(
                "INSERT INTO commerce_uniques(deployment,kind,key,record_id) VALUES(?,?,?,?)",
                params![self.deployment, "checkout", reference, text(row, "id")?],
            )
            .map_err(storage)?;
        Ok(())
    }
    fn record_verified_payment(&self, payment: &Value) -> Result<()> {
        let connection = text(payment, "connectionId")?;
        let app = self.payment_connection(&connection)?;
        let row = ubeeq_commerce::webhook::verified_connection(self, payment, &app)?;
        let revision = app["revision"].as_u64().ok_or(Error::InvalidRecord)?;
        if self.db.execute("UPDATE commerce_connections SET revision=revision+1,payload=? WHERE deployment=? AND id=? AND revision=?",params![row.to_string(),self.deployment,connection,revision]).map_err(storage)?!=1{return Err(Error::StaleRevision);}
        let audit = serde_json::json!({"at":payment["updatedAt"],"actorId":"payment-worker","action":"paypal.payment_verified"});
        self.db.execute("INSERT INTO commerce_connection_audit(id,deployment,connection,payload) VALUES(lower(hex(randomblob(16))),?,?,?)",params![self.deployment,connection,audit.to_string()]).map_err(storage)?;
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

/// Read customer history after refreshing dynamic collections.
#[cfg(feature = "access")]
pub fn history(
    db: &mut Connection,
    deployment: &str,
    subject: &str,
    clock: impl FnOnce() -> OffsetDateTime,
) -> Result<Value> {
    atomic(db, deployment, |tx| {
        ubeeq_commerce::history(tx, subject, clock())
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

#[cfg(feature = "access")]
pub use members::customer_library;
#[cfg(feature = "access")]
pub use ubeeq_commerce::refresh::CollectionSource;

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
    struct Reader<'a>(&'a mut Connection, &'a str);
    impl ubeeq_commerce::member::Repository for Reader<'_> {
        type Tx<'a> = Local<'a>;
        fn transaction<T>(&mut self, operation: impl FnOnce(&Local<'_>) -> Result<T>) -> Result<T> {
            atomic(self.0, self.1, operation)
        }
    }
    use ubeeq_commerce::refresh;
    let offers = atomic(db, deployment, |tx| {
        refresh::candidates(tx, subject, clock())
    })?;
    refresh::run(&mut Reader(db, deployment), offers, source, &clock)?;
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

#[cfg(all(test, feature = "access"))]
mod downloads;

#[cfg(all(test, feature = "access"))]
mod checkout;

#[cfg(all(test, feature = "access"))]
mod settlement;

#[cfg(all(test, feature = "access"))]
mod events;

/// Run one local commerce write with the existing encrypted payload key.
/// Perform provider I/O between transactions and recheck the merchant snapshot
/// before committing evidence. Errors always roll back the transaction.
pub fn encrypted_transaction<T>(
    db: &mut Connection,
    deployment: &str,
    secret: &str,
    operation: impl FnOnce(&Local<'_>) -> Result<T>,
) -> Result<T> {
    let cipher = members::Cipher::new(secret)?;
    atomic(db, deployment, |tx| {
        operation(&Local {
            members: Some(&cipher),
            ..*tx
        })
    })
}

impl Local<'_> {
    /// Compare the entire result with the snapshot used for provider reads.
    pub fn payment_connection(&self, id: &str) -> Result<Value> {
        let (payload,owner,environment,revision):(String,String,String,u64)=self.db.query_row("SELECT payload,owner,environment,revision FROM commerce_connections WHERE deployment=? AND id=?",params![self.deployment,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).map_err(storage)?;
        let row: Value = serde_json::from_str(&payload).map_err(|_| Error::InvalidRecord)?;
        self.validate(&row)?;
        if row["id"] != id
            || row["ownerId"] != owner
            || row["environment"] != environment
            || row["revision"] != revision
            || row["state"] == "disconnected"
        {
            return Err(Error::ForeignScope);
        }
        Ok(row)
    }
}

#[cfg(all(test, feature = "access"))]
mod external;
