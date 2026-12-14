//! Local SDK credentials use the Node scrypt defaults and the UTF-8
//! representation of the hex salt. Keep credential evidence private.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use subtle::ConstantTimeEq;
use ubeeq_commerce::member::session::credentials::{PasswordAuthority, PasswordUpdate};
use zeroize::Zeroizing;

#[derive(PartialEq)]
pub struct Witness {
    user: String,
    email: String,
    hash: Zeroizing<String>,
    salt: String,
    status: String,
    scope: String,
    roles: String,
    scopes: String,
    verified: i64,
    state: String,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("string write");
    }
    result
}

fn derive(password: &str, salt: &str) -> Result<Zeroizing<String>> {
    let params = scrypt::Params::new(14, 8, 1, 64).map_err(|_| Error::AccountUnavailable)?;
    let mut output = Zeroizing::new([0u8; 64]);
    scrypt::scrypt(
        password.as_bytes(),
        salt.as_bytes(),
        &params,
        &mut output[..],
    )
    .map_err(|_| Error::AccountUnavailable)?;
    Ok(Zeroizing::new(hex(&output[..])))
}

impl Witness {
    fn matches(&self, password: &str) -> Result<bool> {
        let actual = derive(password, &self.salt)?;
        Ok(bool::from(actual.as_bytes().ct_eq(self.hash.as_bytes())))
    }
}

impl<P: Profiles> Identity<'_, P> {
    fn credential(&self, id: Option<&str>, email: Option<&str>) -> Result<Option<Witness>> {
        self.db.query_row(
            "SELECT id,email,password_hash,salt,status,account_scope,roles_json,scopes_json,email_verified,customer_password_state
             FROM ubeeq_accounts WHERE id=? OR email=?",params![id,email],|row|Ok(Witness{
                user:row.get(0)?,email:row.get(1)?,hash:Zeroizing::new(row.get(2)?),salt:row.get(3)?,
                status:row.get(4)?,scope:row.get(5)?,roles:row.get(6)?,scopes:row.get(7)?,
                verified:row.get(8)?,state:row.get(9)?
             })
        ).optional().map_err(storage)
    }
    fn recheck(&mut self, witness: &Witness) -> Result<()> {
        if self.credential(Some(&witness.user), None)?.as_ref() != Some(witness) {
            return Err(Error::InvalidCredentials);
        }
        let identity = self
            .current_identity(&witness.user)?
            .ok_or(Error::StandardSignInRequired)?;
        if identity["standardSignInRequired"] != false
            || identity["emailVerified"] != true
            || !self.ordinary_customer(&witness.user)?
        {
            return Err(Error::StandardSignInRequired);
        }
        Ok(())
    }
}

impl<P: Profiles> PasswordAuthority for Identity<'_, P> {
    type Witness = Witness;
    fn verify_password(&mut self, email: &str, password: &str) -> Result<(String, Witness)> {
        if password.encode_utf16().count() > 128 {
            return Err(Error::InvalidCredentials);
        }
        let Some(row) = self.credential(None, Some(email))? else {
            let _ = derive(password, "customer-dummy-salt")?;
            return Err(Error::InvalidCredentials);
        };
        if !row.matches(password)? || row.state != "set" {
            return Err(Error::InvalidCredentials);
        }
        self.recheck(&row)?;
        Ok((row.user.clone(), row))
    }

    fn accept_password<T>(
        &mut self,
        proof: Witness,
        accept: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.guarded(|this| {
            this.recheck(&proof)?;
            this.profiles.authorize_password(this.db, &proof.user)?;
            this.recheck(&proof)?;
            accept(this)
        })
    }

    fn apply_password(
        &mut self,
        update: PasswordUpdate<'_>,
        prepare: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if !(12..=128).contains(&update.next.encode_utf16().count())
            || update
                .previous
                .is_some_and(|p| p.encode_utf16().count() > 128)
        {
            return Err(Error::PasswordRequirements);
        }
        let user = update.user;
        let row = self
            .credential(Some(user), None)?
            .ok_or(Error::InvalidCredentials)?;
        self.recheck(&row)?;
        let kind = if let Some(previous) = update.previous {
            if row.state != "set" || !row.matches(previous)? {
                return Err(Error::InvalidCredentials);
            }
            "change"
        } else {
            if row.state != "unset" {
                return Err(Error::PasswordAlreadySet);
            }
            "initial"
        };
        let mut bytes = [0u8; 24];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| Error::AccountUnavailable)?;
        let salt = hex(&bytes);
        let hash = derive(update.next, &salt)?;
        let at = update
            .at
            .to_offset(time::UtcOffset::UTC)
            .format(&time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
            ))
            .map_err(|_| Error::InvalidRecord)?;
        self.guarded(|this| {
            this.recheck(&row)?;
            this.profiles.authorize_password(this.db,user)?;
            this.recheck(&row)?;
            prepare(this)?;
            this.recheck(&row)?;
            let sql = "UPDATE ubeeq_accounts SET password_hash=?,salt=?,customer_password_state='set',updated_at=?
                 WHERE id=? AND status='active' AND account_scope='customer_account' AND email_verified=1";
            let changed = this.db.execute(sql, params![hash.as_str(), salt, at, user]).map_err(storage)?;
            if changed != 1 { return Err(Error::IdentityConflict); }
            if kind == "change" {
                let revoke = "UPDATE ubeeq_sessions SET revoked_at=? WHERE account_id=? AND revoked_at IS NULL";
                this.db.execute(revoke, params![at, user]).map_err(storage)?;
            }
            let receipt = json!({
                "schemaVersion":1, "operationId":update.operation, "userId":user,
                "kind":kind, "provider":"local", "appliedAt":at
            });
            let insert = "INSERT INTO ubeeq_customer_password_effects(id,user_id,kind,applied_at,payload) VALUES(?,?,?,?,?)";
            let values=params![update.operation,user,kind,at,receipt.to_string()];
            this.db.execute(insert, values).map_err(storage)?;
            Ok(())
        })
    }
}
