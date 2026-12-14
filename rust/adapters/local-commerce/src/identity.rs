//! Current local SDK authority. The configured identity database and host
//! must belong to the same deployment and cell as the Commerce connection.
use super::*;
use rusqlite::OptionalExtension;
use serde_json::json;
use time::format_description::well_known::Rfc3339;
use ubeeq_commerce::member::{
    Authority,
    session::{LocalAuthority, Proof, Receipt, SessionAuthority},
};

/// Host policy and profile storage. The callback runs while the SDK writer
/// is held. Join the supplied connection for SDK-local reads.
pub trait Profiles {
    fn profile(&mut self, db: &Connection, user: &str) -> Result<Option<Value>>;
    fn create_if_absent(&mut self, db: &Connection, profile: &Value) -> Result<Value>;
    fn ordinary_customer(&mut self, db: &Connection, user: &str) -> Result<bool>;
    fn authorize_password(&mut self, db: &Connection, user: &str) -> Result<()>;
}

pub struct Identity<'a, P> {
    db: &'a Connection,
    profiles: P,
}
impl<'a, P: Profiles> Identity<'a, P> {
    pub fn new(db: &'a Connection, profiles: P) -> Result<Self> {
        db.prepare("SELECT account_scope_at_issue FROM ubeeq_sessions LIMIT 0")
            .map_err(storage)?;
        db.prepare("SELECT account_scope,roles_json,scopes_json,email_verified,customer_password_state FROM ubeeq_accounts LIMIT 0").map_err(storage)?;
        Ok(Self { db, profiles })
    }

    fn guarded<T>(&mut self, operation: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        let result = operation(self)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}

fn strings(encoded: String) -> Result<Vec<String>> {
    let values: Vec<String> =
        serde_json::from_str(&encoded).map_err(|_| Error::AccountUnavailable)?;
    if values.iter().any(String::is_empty) {
        return Err(Error::AccountUnavailable);
    }
    Ok(values)
}

impl<P: Profiles> Authority for Identity<'_, P> {
    fn account(&mut self, user: &str) -> Result<Option<Value>> {
        self.db
            .query_row(
                "SELECT status,created_at,updated_at FROM ubeeq_accounts WHERE id=?",
                [user],
                |r| {
                    Ok(
                        json!({"id":user,"subjectId":user,"status":r.get::<_,String>(0)?,
                "createdAt":r.get::<_,String>(1)?,"updatedAt":r.get::<_,String>(2)?}),
                    )
                },
            )
            .optional()
            .map_err(storage)
    }
    fn subject(&mut self, user: &str) -> Result<Option<Value>> {
        let row=self.db.query_row(
            "SELECT email,account_scope,roles_json,scopes_json,email_verified FROM ubeeq_accounts WHERE id=? AND status='active'",[user],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?))
        ).optional().map_err(storage)?;
        let Some((email, scope, roles, scopes, verified)) = row else {
            return Ok(None);
        };
        if !matches!(scope.as_str(), "creator_operator" | "customer_account")
            || !matches!(verified, 0 | 1)
        {
            return Err(Error::AccountUnavailable);
        }
        let mut subject = json!({"id":user,"email":email,"accountScope":scope,"roles":strings(roles)?,"scopes":strings(scopes)?});
        if verified == 1 {
            subject["emailVerified"] = json!(true);
        }
        Ok(Some(subject))
    }
    fn profile(&mut self, user: &str) -> Result<Option<Value>> {
        self.profiles.profile(self.db, user)
    }
    fn create_profile_if_absent(&mut self, profile: &Value) -> Result<Value> {
        self.profiles.create_if_absent(self.db, profile)
    }
}

impl<P: Profiles> SessionAuthority for Identity<'_, P> {
    fn ordinary_customer(&mut self, user: &str) -> Result<bool> {
        self.profiles.ordinary_customer(self.db, user)
    }
    fn current_identity(&mut self, user: &str) -> Result<Option<Value>> {
        let Some(subject) = self.subject(user)? else {
            return Ok(None);
        };
        let Some(account) = self.account(user)? else {
            return Ok(None);
        };
        let state: String = self
            .db
            .query_row(
                "SELECT customer_password_state FROM ubeeq_accounts WHERE id=?",
                [user],
                |r| r.get(0),
            )
            .map_err(storage)?;
        if !matches!(state.as_str(), "set" | "unset") {
            return Err(Error::AccountUnavailable);
        }
        let standard = subject["accountScope"] != "customer_account"
            || subject["roles"]
                .as_array()
                .ok_or(Error::AccountUnavailable)?
                .iter()
                .any(|role| {
                    matches!(
                        role.as_str(),
                        Some(
                            "Admins"
                                | "admin"
                                | "Creators"
                                | "creator"
                                | "Contributors"
                                | "contributor"
                                | "Artists"
                        )
                    )
                });
        Ok(Some(
            json!({"userId":user,"email":subject["email"],"providerUsername":subject["email"],
            "emailVerified":subject["emailVerified"]==true,"accountScope":subject["accountScope"],
            "account":account,"provider":"local","passwordSetupRequired":state=="unset",
            "standardSignInRequired":standard}),
        ))
    }
    fn password_receipt(&mut self, user: &str, operation: &str) -> Result<Receipt> {
        let row=self.db.query_row("SELECT kind,applied_at,payload FROM ubeeq_customer_password_effects WHERE user_id=? AND id=?",params![user,operation],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional().map_err(storage)?;
        let Some((kind, at, payload)) = row else {
            return Ok(Receipt::Missing);
        };
        let value: Value = serde_json::from_str(&payload).map_err(|_| Error::InvalidRecord)?;
        if value["kind"] != kind
            || value["appliedAt"] != at
            || value["userId"] != user
            || value["operationId"] != operation
            || value["provider"] != "local"
        {
            return Err(Error::PasswordRecoveryRequired);
        }
        Ok(Receipt::Found(value))
    }
    fn with_password_authority<T>(
        &mut self,
        user: &str,
        accept: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.guarded(|this| {
            this.profiles.authorize_password(this.db, user)?;
            accept(this)
        })
    }
}

impl<P: Profiles> LocalAuthority for Identity<'_, P> {
    fn verify_session(&mut self, credential: &str) -> Result<Proof> {
        use ring::digest::{SHA256, digest};
        let hash: String = digest(&SHA256, credential.as_bytes())
            .as_ref()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect();
        let (user,expiry)=self.db.query_row(
            "SELECT s.account_id,s.expires_at FROM ubeeq_sessions s JOIN ubeeq_accounts a ON a.id=s.account_id
             WHERE s.token_hash=? AND s.revoked_at IS NULL AND s.account_scope_at_issue=a.account_scope
             AND a.status='active' AND a.account_scope='customer_account'",
            [hash],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))
        ).optional().map_err(storage)?.ok_or(Error::AuthenticationRequired)?;
        let expires_at =
            OffsetDateTime::parse(&expiry, &Rfc3339).map_err(|_| Error::AuthenticationRequired)?;
        Ok(Proof { user, expires_at })
    }
    fn with_verified_session<T>(
        &mut self,
        credential: &str,
        accept: impl FnOnce(&mut Self, Proof) -> Result<T>,
    ) -> Result<T> {
        self.guarded(|this| {
            let proof = this.verify_session(credential)?;
            this.profiles.authorize_password(this.db, &proof.user)?;
            accept(this, proof)
        })
    }
}
pub mod passwords;
