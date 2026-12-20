//! Session photography decisions and the retained private state. Challenge
//! and session records carry digests only. Do not serialize this state as a
//! client response.
use super::*;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use ubeeq_ecmascript_date::{Utc, parse};
use uuid::Uuid;

/// Definite failure after the challenge invalidation has committed.
pub const CODE_DELIVERY_FAILED: Error = error(
    503,
    "The code could not be delivered. Please try again later.",
);
const EXPIRED: Error = error(
    401,
    "The code is invalid or expired. Request a new code if needed.",
);
const NO_SESSION: Error = error(401, "Sign in with a new email code to continue.");

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub description: String,
    pub duration_minutes: u32,
    pub price_label: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Slot {
    pub id: String,
    pub package_id: String,
    pub starts_at: String,
    pub ends_at: String,
    pub location: String,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BookingStatus {
    Requested,
    Confirmed,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Booking {
    pub id: String,
    pub slot_id: String,
    pub email: String,
    pub name: String,
    pub notes: String,
    pub status: BookingStatus,
    pub created_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Gallery {
    pub id: String,
    pub title: String,
    pub emails: Vec<String>,
    pub asset_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_work_ids: Option<BTreeMap<String, String>>,
    pub downloads: bool,
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}
impl Gallery {
    pub fn active_at(&self, now: i64) -> bool {
        self.active
            && self.expires_at.as_deref().is_none_or(|end| {
                end.is_empty() || parse(end, &Utc).is_some_and(|until| until > now as f64)
            })
    }
    fn allows(&self, email: &str, now: i64) -> bool {
        self.active_at(now) && self.emails.iter().any(|entry| entry == email)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub id: String,
    pub email: String,
    pub scope: String,
    pub digest: String,
    pub expires: i64,
    pub attempts: u32,
    pub eligible: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub digest: String,
    pub email: String,
    pub scope: String,
    pub expires: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub email_hash: String,
    pub ip_hash: String,
    pub at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub revision: u64,
    pub enabled: bool,
    pub timezone: String,
    pub packages: Vec<Package>,
    pub slots: Vec<Slot>,
    pub bookings: Vec<Booking>,
    pub galleries: Vec<Gallery>,
    pub challenges: Vec<Challenge>,
    pub sessions: Vec<Session>,
    pub requests: Vec<Request>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            revision: 0,
            enabled: false,
            timezone: "UTC".into(),
            packages: vec![],
            slots: vec![],
            bookings: vec![],
            galleries: vec![],
            challenges: vec![],
            sessions: vec![],
            requests: vec![],
        }
    }
}

impl State {
    /// Apply a host-authorized edit to a candidate copy, including the
    /// normal expiry sweep. A conflict must discard the entire change.
    pub fn edit<R>(
        mut self,
        now: i64,
        apply: impl FnOnce(&mut Self) -> Result<R, Error>,
    ) -> Result<Change<Self, R>, Error> {
        let expected_revision = self.revision;
        self.challenges.retain(|c| c.expires > now);
        self.sessions.retain(|s| s.expires > now);
        self.requests.retain(|r| r.at > now.saturating_sub(HOUR));
        let reply = apply(&mut self)?;
        self.revision = next(expected_revision)?;
        Ok(Change {
            record: self,
            expected_revision,
            reply,
            notice: None,
        })
    }
    fn eligible(&self, address: &str, scope: &str, now: i64) -> bool {
        scope == "booking"
            || self
                .galleries
                .iter()
                .any(|g| (scope == "client-list" || scope == g.id) && g.allows(address, now))
    }
    pub fn request_code(
        self,
        address: &Value,
        scope: &str,
        ip: &str,
        now: i64,
    ) -> Result<Change<Self, Value>, Error> {
        let address = email(address)?;
        let id = Uuid::new_v4().to_string();
        let code = OsRng.gen_range(100_000..1_000_000);
        let mut change=self.edit(now,|state|{
            if !state.enabled {return Err(error(404,"Session photography is unavailable."));}
            let email_hash=digest(&address);
            let ip_hash=digest(ip);
            if state.requests.iter().filter(|r|r.email_hash==email_hash).count()>=5
                || state.requests.iter().any(|r|r.email_hash==email_hash && r.at>now.saturating_sub(MINUTE))
                || state.requests.iter().filter(|r|r.ip_hash==ip_hash).count()>=20
                || state.challenges.len()>=200{
                return Err(error(429,"Please wait before requesting another code."));
            }
            let eligible=state.eligible(&address,scope,now);
            state.requests.push(Request{email_hash,ip_hash,at:now});
            state.challenges.retain(|c|c.email!=address || c.scope!=scope);
            state.challenges.push(Challenge{id:id.clone(),email:address.clone(),scope:scope.to_string(),
                digest:digest(&format!("{id}{code}")),expires:deadline(now,10*MINUTE)?,attempts:0,eligible});
            Ok(json!({"challengeId":id,"message":"If this email can access the requested service, a code has been sent. It expires in 10 minutes."}))
        })?;
        if change.record.challenges.last().is_some_and(|c| c.eligible) {
            change.notice = Some(Notice {
                email: address,
                subject: "Your client access code",
                message: format!(
                    "Your one-time code is {code}. It expires in 10 minutes. If you did not request this code, ignore this email."
                ),
            });
        }
        Ok(change)
    }

    /// Invalidate only the original challenge after a delivery failure.
    /// Preserve newer challenges and the recorded request allowance.
    pub fn failed_delivery(self, id: &str, now: i64) -> Result<Change<Self, ()>, Error> {
        self.edit(now, |state| {
            state.challenges.retain(|c| c.id != id);
            Ok(())
        })
    }

    /// Commit even when the inner reply is an error. This is how failed
    /// attempts and expiry survive concurrent verification requests.
    pub fn verify_code(
        self,
        id: &str,
        code: &str,
        now: i64,
    ) -> Result<Change<Self, Result<Value, Error>>, Error> {
        self.edit(now, |state| {
            if !state.enabled {
                return Ok(Err(EXPIRED));
            }
            let Some(challenge) = state
                .challenges
                .iter_mut()
                .find(|c| c.id == id && c.attempts < 5)
            else {
                return Ok(Err(EXPIRED));
            };
            challenge.attempts += 1;
            if code.len() != 6
                || !code.bytes().all(|b| b.is_ascii_digit())
                || !matches_secret(&challenge.digest, &digest(&format!("{id}{code}")))
                || !challenge.eligible
            {
                return Ok(Err(EXPIRED));
            }
            let (email, scope) = (challenge.email.clone(), challenge.scope.clone());
            if !state.eligible(&email, &scope, now) {
                return Ok(Err(EXPIRED));
            }
            let secret = token()?;
            let expires = deadline(now, HOUR)?;
            state.challenges.retain(|c| c.id != id);
            state.sessions.push(Session {
                digest: digest(&secret),
                email,
                scope,
                expires,
            });
            Ok(Ok(json!({"token":secret,"expiresAt":iso(expires)?})))
        })
    }

    pub fn session(&self, secret: &str, scope: &str, now: i64) -> Result<&Session, Error> {
        if !self.enabled || secret.is_empty() {
            return Err(NO_SESSION);
        }
        let hash = digest(secret);
        self.sessions
            .iter()
            .find(|s| s.scope == scope && s.expires > now && matches_secret(&s.digest, &hash))
            .ok_or(NO_SESSION)
    }
    pub fn gallery(&self, id: &str, secret: &str, now: i64) -> Result<&Gallery, Error> {
        let session = self
            .session(secret, "client-list", now)
            .or_else(|_| self.session(secret, id, now))?;
        self.galleries
            .iter()
            .find(|g| g.id == id && g.allows(&session.email, now))
            .ok_or(error(
                403,
                "This gallery is no longer available to this email address.",
            ))
    }
    pub fn book(
        self,
        secret: &str,
        input: &Value,
        now: i64,
    ) -> Result<Change<Self, Booking>, Error> {
        self.edit(now, |state| {
            let session = state.session(secret, "booking", now)?;
            let slot = state
                .slots
                .iter()
                .find(|s| input["slotId"] == s.id)
                .filter(|s| parse(&s.starts_at, &Utc).is_some_and(|start| start > now as f64))
                .ok_or(error(409, "This time is no longer available."))?;
            if state
                .bookings
                .iter()
                .any(|b| b.slot_id == slot.id && b.status != BookingStatus::Cancelled)
            {
                return Err(error(
                    409,
                    "This time has already been requested. Choose another time.",
                ));
            }
            let invalid = error(422, "Enter your name and notes of up to 2,000 characters.");
            let name = input["name"]
                .as_str()
                .filter(|s| s.encode_utf16().count() <= 200)
                .map(|s| s.trim_matches(whitespace))
                .filter(|s| !s.is_empty())
                .ok_or(invalid)?;
            let notes = match input.get("notes") {
                None => "",
                Some(Value::String(text)) if text.encode_utf16().count() <= 2000 => text,
                Some(_) => return Err(invalid),
            };
            if state
                .bookings
                .iter()
                .filter(|b| b.email == session.email && b.status != BookingStatus::Cancelled)
                .count()
                >= 10
            {
                return Err(error(
                    429,
                    "Please contact the photographer before requesting more sessions.",
                ));
            }
            if state.bookings.len() >= 500 {
                return Err(error(
                    422,
                    "Booking capacity has been reached. Please contact the photographer.",
                ));
            }
            let booking = Booking {
                id: Uuid::new_v4().to_string(),
                slot_id: slot.id.clone(),
                email: session.email.clone(),
                name: name.to_string(),
                notes: notes.to_string(),
                status: BookingStatus::Requested,
                created_at: iso(now)?,
            };
            state.bookings.push(booking.clone());
            Ok(booking)
        })
    }
    pub fn logout(self, secret: &str, now: i64) -> Result<Change<Self, ()>, Error> {
        let hash = digest(secret);
        self.edit(now, |state| {
            state.sessions.retain(|s| !matches_secret(&s.digest, &hash));
            Ok(())
        })
    }
}
