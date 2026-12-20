//! Mailing-list decisions. Keep the IP reservation even if a later email
//! limit rejects the request. Store a confirmation and its optional grant
//! atomically so simultaneous submissions cannot issue two grants.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use url::Url;
use uuid::Uuid;

/// Use only on definite delivery failure. Keep the request allowance
/// and pending confirmation. Unknown delivery is an outbox concern.
pub const SIGNUP_DELIVERY_FAILED: Error = error(
    503,
    "The confirmation email could not be delivered. Please try again later.",
);
const DISABLED: Error = error(404, "This mailing list is unavailable.");
const INVALID_CONFIRMATION: Error = error(401, "This confirmation is invalid or expired.");
const INVALID_UNSUBSCRIBE: Error = error(401, "This unsubscribe link is invalid.");

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub id: String,
    pub title: String,
    pub description: String,
    pub asset_ids: Vec<String>,
    pub asset_work_ids: BTreeMap<String, String>,
    pub enabled: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub revision: u64,
    pub enabled: bool,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub description: String,
    pub offers: Vec<Offer>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: "profile".into(),
            revision: 0,
            enabled: false,
            title: "Letters and updates".into(),
            sender_name: None,
            description: String::new(),
            offers: vec![],
        }
    }
}
impl Profile {
    pub fn consent(&self) -> String {
        let sender = self.sender_name.as_deref().unwrap_or(&self.title);
        format!(
            "Receive {} emails from {sender}. Unsubscribe at any time.",
            self.title
        )
    }

    fn available(&self, id: &str) -> Option<&Offer> {
        self.offers
            .iter()
            .find(|offer| offer.id == id && offer.enabled)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pending {
    pub hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    pub expires_at: i64,
    pub consent_text: String,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Active,
    Unsubscribed,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Subscriber {
    pub id: String,
    pub revision: u64,
    pub email: String,
    pub status: Status,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsubscribe_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_requested_at: Option<i64>,
    pub request_times: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub revision: u64,
    pub email: String,
    pub offer_id: String,
    pub hash: String,
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub id: String,
    pub revision: u64,
    pub count: u64,
}

/// Bind all three reads (profile, rate, subscriber) to one scope. Recheck
/// the captured profile revision on commit. The request contains private data.
pub struct Signup<'a> {
    profile: &'a Profile,
    address: String,
    offer_id: Option<String>,
    subscriber_id: String,
    rate_id: String,
    now: i64,
}
impl<'a> Signup<'a> {
    pub fn new(profile: &'a Profile, input: &Value, ip: &str, now: i64) -> Result<Self, Error> {
        if !profile.enabled {
            return Err(DISABLED);
        }
        if input["consent"] != true {
            return Err(error(422, "Choose to receive emails before subscribing."));
        }
        let address = email(&input["email"])?;
        let offer_id = input["offerId"].as_str().filter(|s| !s.is_empty());
        if offer_id.is_some_and(|id| profile.available(id).is_none()) {
            return Err(error(404, "This offer is unavailable."));
        }
        Ok(Self {
            profile,
            subscriber_id: digest(&address),
            rate_id: format!("{}.{}", digest(ip), now.div_euclid(HOUR)),
            address,
            offer_id: offer_id.map(str::to_owned),
            now,
        })
    }

    pub fn subscriber_id(&self) -> &str {
        &self.subscriber_id
    }
    pub fn rate_id(&self) -> &str {
        &self.rate_id
    }

    pub fn reserve(&self, previous: Option<Rate>) -> Result<Change<Rate, ()>, Error> {
        let mut row = previous.unwrap_or_else(|| Rate {
            id: self.rate_id.clone(),
            revision: 0,
            count: 0,
        });
        if row.id != self.rate_id {
            return Err(UNAVAILABLE);
        }
        if row.count >= 20 {
            return Err(error(429, "Please wait before trying again."));
        }
        let expected_revision = row.revision;
        row.revision = next(expected_revision)?;
        row.count += 1;
        Ok(Change {
            expected_revision,
            record: row,
            reply: (),
            notice: None,
        })
    }

    pub fn subscribe(
        &self,
        creator: &str,
        origin: &str,
        previous: Option<Subscriber>,
    ) -> Result<Change<Subscriber, Value>, Error> {
        let now = self.now;
        let mut row = match previous {
            Some(row) if row.id == self.subscriber_id && row.email == self.address => row,
            Some(_) => return Err(UNAVAILABLE),
            None => Subscriber {
                id: self.subscriber_id.clone(),
                revision: 0,
                email: self.address.clone(),
                status: Status::Pending,
                created_at: iso(now)?,
                request_times: vec![],
                confirmed_at: None,
                consent_text: None,
                unsubscribe_token: None,
                last_requested_at: None,
                pending: None,
            },
        };
        row.request_times.retain(|&t| t > now.saturating_sub(HOUR));
        if row.request_times.len() >= 5
            || row
                .last_requested_at
                .is_some_and(|t| t > now.saturating_sub(MINUTE))
        {
            return Err(error(
                429,
                "Please wait before requesting another confirmation.",
            ));
        }
        let secret = token()?;
        let url = link(origin, creator, "confirm", &row.id, &secret)?;
        let consent = self.profile.consent();
        let expected_revision = row.revision;
        row.revision = next(expected_revision)?;
        row.request_times.push(now);
        row.last_requested_at = Some(now);
        row.pending = Some(Pending {
            hash: digest(&secret),
            offer_id: self.offer_id.clone(),
            expires_at: deadline(now, 24 * HOUR)?,
            consent_text: consent.clone(),
        });
        let notice = Notice {
            email: self.address.clone(),
            subject: "Confirm your mailing-list signup",
            message: format!(
                "Confirm that you want to receive emails from {}:\n\n{url}\n\n{consent}\nThis link expires in 24 hours. If you did not request this signup, ignore this email.",
                self.profile.title
            ),
        };
        Ok(Change {
            expected_revision,
            record: row,
            notice: Some(notice),
            reply: json!({"message":"Check your inbox to confirm your signup. No subscription is activated until you confirm."}),
        })
    }
}

fn link(
    origin: &str,
    creator: &str,
    action: &str,
    id: &str,
    secret: &str,
) -> Result<String, Error> {
    let invalid = error(503, "The platform application URL is not configured.");
    let url = Url::parse(origin).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid);
    }
    if matches!(creator, "" | "." | "..")
        || secret.is_empty()
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(UNAVAILABLE);
    }
    // Match encodeURIComponent, including escaped path separators.
    let mut segment = String::new();
    for b in creator.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            segment.push(b as char);
        } else {
            use std::fmt::Write;
            write!(segment, "%{b:02X}").expect("write to memory");
        }
    }
    Ok(format!(
        "{}/mailing/{segment}/{action}/{id}#{secret}",
        url.origin().ascii_serialization()
    ))
}

/// One atomic change consumes the pending confirmation and optionally
/// creates a grant. Advance the subscriber by two revisions to match the
/// historical activate + clear-pending writes, with no intermediate state.
#[must_use]
pub struct Confirmation {
    pub subscriber: Change<Subscriber, Value>,
    pub grant: Option<Grant>,
}
impl Confirmation {
    /// Report delivery only after an actual acknowledgement. Uncertain
    /// delivery must be reconciled by the host before any retry.
    pub fn reply(&self, sent: bool) -> Value {
        let mut result = self.subscriber.reply.clone();
        result["notification"] = json!(if sent { "sent" } else { "failed" });
        result
    }
}
pub fn confirm(
    profile: &Profile,
    creator: &str,
    origin: &str,
    id: &str,
    secret: &str,
    previous: Option<Subscriber>,
    now: i64,
) -> Result<Confirmation, Error> {
    if !profile.enabled {
        return Err(DISABLED);
    }
    let mut row = previous
        .filter(|s| s.id == id && digest(&s.email) == id)
        .ok_or(INVALID_CONFIRMATION)?;
    let pending = row
        .pending
        .take()
        .filter(|p| {
            p.expires_at > now && !secret.is_empty() && matches_secret(&p.hash, &digest(secret))
        })
        .ok_or(INVALID_CONFIRMATION)?;
    let expected_revision = row.revision;
    row.revision = next(next(expected_revision)?)?;
    row.status = Status::Active;
    row.confirmed_at = Some(iso(now)?);
    row.consent_text = Some(pending.consent_text);
    if row.unsubscribe_token.is_none() {
        row.unsubscribe_token = Some(token()?);
    }
    let unsubscribe = link(
        origin,
        creator,
        "unsubscribe",
        id,
        row.unsubscribe_token.as_deref().ok_or(UNAVAILABLE)?,
    )?;
    let offer = pending
        .offer_id
        .as_ref()
        .and_then(|id| profile.available(id));
    let message = if pending.offer_id.is_some() && offer.is_none() {
        "Your signup is confirmed. The selected offer is no longer available."
    } else {
        "Your signup is confirmed."
    };
    let mut reply = json!({"message":message,"unsubscribeUrl":unsubscribe});
    let mut body = format!("You are subscribed to {}.", profile.title);
    let grant = if let Some(offer) = offer {
        let id = Uuid::new_v4().to_string();
        let secret = token()?;
        let expires_at = deadline(now, 7 * 24 * HOUR)?;
        let url = link(origin, creator, "download", &id, &secret)?;
        body.push_str(&format!(
            "\n\nYour offer: {}\n{url}\nThe download link is available for seven days.",
            offer.title
        ));
        reply["grantId"] = json!(id);
        reply["token"] = json!(secret);
        reply["offer"] = json!({"id":offer.id,"title":offer.title,"assetIds":offer.asset_ids});
        reply["expiresAt"] = json!(iso(expires_at)?);
        Some(Grant {
            id,
            revision: 1,
            email: row.email.clone(),
            offer_id: offer.id.clone(),
            hash: digest(&secret),
            expires_at,
        })
    } else {
        None
    };
    body.push_str(&format!("\n\nUnsubscribe at any time:\n{unsubscribe}"));
    let notice = Notice {
        email: row.email.clone(),
        subject: "Your signup is confirmed",
        message: body,
    };
    Ok(Confirmation {
        subscriber: Change {
            expected_revision,
            record: row,
            reply,
            notice: Some(notice),
        },
        grant,
    })
}

pub fn unsubscribe(
    id: &str,
    secret: &str,
    previous: Option<Subscriber>,
) -> Result<Change<Subscriber, Value>, Error> {
    let mut row = previous
        .filter(|row| {
            row.id == id
                && digest(&row.email) == id
                && row
                    .unsubscribe_token
                    .as_ref()
                    .is_some_and(|s| matches_secret(s, secret))
        })
        .ok_or(INVALID_UNSUBSCRIBE)?;
    let expected_revision = row.revision;
    row.revision = next(expected_revision)?;
    row.status = Status::Unsubscribed;
    row.pending = None;
    Ok(Change {
        expected_revision,
        record: row,
        reply: json!({"message":"You have been unsubscribed. You can sign up again at any time."}),
        notice: None,
    })
}

/// The public free-offer service and mailing API have different legacy
/// responses for an unavailable list and an invalid link.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Download {
    Mailing,
    FreeOffer,
}

pub fn verify_download<'a>(
    mode: Download,
    profile: &'a Profile,
    id: &str,
    grant: Option<&Grant>,
    secret: &str,
    now: i64,
) -> Result<&'a Offer, Error> {
    if mode == Download::FreeOffer && !profile.enabled {
        return Err(error(404, "Mailing list is unavailable."));
    }
    let invalid = match mode {
        Download::FreeOffer => error(401, "Download link is invalid or expired."),
        Download::Mailing => error(401, "This download link is invalid or expired."),
    };
    let grant = grant
        .filter(|g| {
            profile.enabled
                && g.id == id
                && g.expires_at > now
                && !secret.is_empty()
                && matches_secret(&g.hash, &digest(secret))
        })
        .ok_or(invalid)?;
    profile
        .available(&grant.offer_id)
        .ok_or(error(403, "This offer is no longer available."))
}

pub fn subscribers_csv(rows: &[Subscriber]) -> String {
    let mut text =
        String::from("\u{feff}\"Email\",\"Status\",\"Confirmed at (UTC)\",\"Consent text\"\r\n");
    for row in rows.iter().filter(|r| r.status == Status::Active) {
        let fields = [
            row.email.as_str(),
            "active",
            row.confirmed_at.as_deref().unwrap_or_default(),
            row.consent_text.as_deref().unwrap_or_default(),
        ];
        text.push_str(&fields.map(csv_field).join(","));
        text.push_str("\r\n");
    }
    text
}
