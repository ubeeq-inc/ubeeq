use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value as V, json};
use std::cell::RefCell;
use ubeeq_commerce::{Error, Result, Transaction, member::session::Revocation};

pub(crate) struct Cipher(LessSafeKey);
impl Cipher {
    pub fn new(key: &str) -> Result<Self> {
        if key.encode_utf16().count() < 32 {
            return Err(Error::Storage);
        }
        let mut hash = digest::Context::new(&digest::SHA256);
        hash.update(b"commerce-state:");
        hash.update(key.as_bytes());
        Ok(Self(LessSafeKey::new(
            UnboundKey::new(&aead::AES_256_GCM, hash.finish().as_ref())
                .map_err(|_| Error::Storage)?,
        )))
    }
    pub fn seal(&self, state: &V) -> Result<String> {
        let mut iv = [0; 12];
        SystemRandom::new()
            .fill(&mut iv)
            .map_err(|_| Error::Storage)?;
        let mut data = serde_json::to_vec(state).map_err(|_| Error::Storage)?;
        let tag = self
            .0
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut data)
            .map_err(|_| Error::Storage)?;
        Ok(json!({"iv":STANDARD.encode(iv),"tag":STANDARD.encode(tag.as_ref()),"data":STANDARD.encode(data)}).to_string())
    }
    pub fn open(&self, text: &str) -> Result<V> {
        let envelope: V = serde_json::from_str(text).map_err(|_| Error::Storage)?;
        let field = |k: &str| {
            STANDARD
                .decode(envelope[k].as_str().ok_or(Error::Storage)?)
                .map_err(|_| Error::Storage)
        };
        let nonce = Nonce::try_assume_unique_for_key(&field("iv")?).map_err(|_| Error::Storage)?;
        let tag = field("tag")?;
        if tag.len() != aead::AES_256_GCM.tag_len() {
            return Err(Error::Storage);
        }
        let mut data = field("data")?;
        data.extend(tag);
        let plain = self
            .0
            .open_in_place(nonce, Aad::empty(), &mut data)
            .map_err(|_| Error::Storage)?;
        let state: V = serde_json::from_slice(plain).map_err(|_| Error::Storage)?;
        if !state["records"]
            .as_object()
            .is_some_and(|r| r.values().all(V::is_object))
            || !state["uniques"].is_object()
            || !state["connections"].is_object()
            || !state["audits"].is_array()
        {
            return Err(Error::Storage);
        }
        Ok(state)
    }
}

pub struct Records<'a> {
    pub(crate) deployment: &'a str,
    pub(crate) state: RefCell<V>,
}
impl Records<'_> {
    fn validate(&self, row: &V, id: &str) -> Result<()> {
        if id.is_empty()
            || row["id"] != id
            || row["deploymentId"] != self.deployment
            || !row["ownerId"].as_str().is_some_and(|s| !s.is_empty())
            || !matches!(row["environment"].as_str(), Some("live" | "sandbox"))
        {
            return Err(Error::ForeignScope);
        }
        Ok(())
    }
}
impl Transaction for Records<'_> {
    fn deployment(&self) -> &str {
        self.deployment
    }
    fn get(&self, kind: &str, id: &str) -> Result<Option<V>> {
        let state = self.state.borrow();
        let row = state["records"][kind].get(id);
        if let Some(v) = row {
            self.validate(v, id)?;
        }
        Ok(row.cloned())
    }
    fn list(&self, kind: &str) -> Result<Vec<V>> {
        let state = self.state.borrow();
        let mut result = vec![];
        if let Some(rows) = state["records"][kind].as_object() {
            for (id, row) in rows {
                self.validate(row, id)?;
                result.push(row.clone())
            }
        }
        result.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        Ok(result)
    }
    fn insert(&self, kind: &str, row: &V, unique: Option<&str>) -> Result<()> {
        let id = row["id"].as_str().ok_or(Error::InvalidRecord)?;
        self.validate(row, id)?;
        if self.get(kind, id)?.is_some() {
            return Err(Error::StaleRevision);
        }
        let mut state = self.state.borrow_mut();
        if let Some(key) = unique {
            let key = format!("{kind}:{key}");
            if state["uniques"].get(&key).is_some() {
                return Err(Error::StaleRevision);
            }
            state["uniques"][key] = json!(id);
        }
        state["records"][kind][id] = row.clone();
        Ok(())
    }
    fn checkout_connection(&self, id: &str) -> Result<Option<V>> {
        let state = self.state.borrow();
        let Some(app) = state["connections"].get(id) else {
            return Ok(None);
        };
        self.validate(app, id)?;
        Ok(Some(app.clone()))
    }
    fn insert_checkout(&self, row: &V, request: &str, reference: &str) -> Result<()> {
        let key = format!("checkout:{reference}");
        if self.state.borrow()["uniques"].get(&key).is_some() {
            return Err(Error::StaleRevision);
        }
        self.insert("checkout", row, Some(request))?;
        self.state.borrow_mut()["uniques"][key] = row["id"].clone();
        Ok(())
    }
    fn record_verified_payment(&self, payment: &V) -> Result<()> {
        let connection = payment["connectionId"]
            .as_str()
            .ok_or(Error::InvalidRecord)?;
        let app = self.state.borrow()["connections"][connection].clone();
        let row = ubeeq_commerce::webhook::verified_connection(self, payment, &app)?;
        let at = &payment["updatedAt"];
        let mut state = self.state.borrow_mut();
        state["audits"].as_array_mut().ok_or(Error::InvalidRecord)?.push(json!({
            "connectionId":connection,"at":at,"actorId":"payment-worker","action":"paypal.payment_verified"
        }));
        state["connections"][connection] = row;
        Ok(())
    }
    fn update(&self, kind: &str, row: &V) -> Result<()> {
        let id = row["id"].as_str().ok_or(Error::InvalidRecord)?;
        self.validate(row, id)?;
        let old = self.get(kind, id)?.ok_or(Error::ForeignScope)?;
        if old["ownerId"] != row["ownerId"] || old["environment"] != row["environment"] {
            return Err(Error::ForeignScope);
        }
        self.state.borrow_mut()["records"][kind][id] = row.clone();
        Ok(())
    }
}
use ubeeq_commerce::member::session::customer_profile::{Ephemeral, Erasure};
impl Revocation for Records<'_> {
    fn remove_session(&self, id: &str) -> Result<()> {
        self.remove_ephemeral(Ephemeral::Session, id)
    }
}
impl Erasure for Records<'_> {
    fn remove_ephemeral(&self, record: Ephemeral, id: &str) -> Result<()> {
        self.remove_temporary(record.kind(), id)
    }
}

#[cfg(feature = "management")]
impl ubeeq_commerce::queue::maintenance::Store for Records<'_> {
    fn remove_counter(
        &self,
        expired: &ubeeq_commerce::queue::maintenance::ExpiredCounter,
    ) -> Result<()> {
        self.remove_temporary("rate", expired.verify(self)?)
    }
}

impl Records<'_> {
    fn remove_temporary(&self, kind: &str, id: &str) -> Result<()> {
        let prefix = format!("{kind}:");
        if self.get(kind, id)?.is_none() {
            return Ok(());
        }
        let mut state = self.state.borrow_mut();
        state["records"][kind]
            .as_object_mut()
            .ok_or(Error::Storage)?
            .remove(id);
        state["uniques"]
            .as_object_mut()
            .ok_or(Error::Storage)?
            .retain(|k, v| !(k.starts_with(&prefix) && v == id));
        Ok(())
    }
}

impl Records<'_> {
    /// Only the pinned connection for a current checkout may supply a vault
    /// reference. Draining connections still service existing subscriptions.
    pub fn payment_connection(&self, order: &V) -> Result<V> {
        let id = order["connectionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(Error::InvalidRecord)?;
        let state = self.state.borrow();
        let checkout = order["id"].as_str().ok_or(Error::InvalidRecord)?;
        if state["records"]["checkout"][checkout] != *order {
            return Err(Error::StaleRevision);
        }
        let row = &state["connections"][id];
        self.validate(row, id)?;
        if order["deploymentId"] != self.deployment
            || row["ownerId"] != order["ownerId"]
            || row["environment"] != order["environment"]
            || row["state"] == "disconnected"
            || (!order["merchantId"].is_null() && order["merchantId"] != row["merchantId"])
            || !row["credentialReference"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        {
            return Err(Error::ForeignScope);
        }
        Ok(row.clone())
    }
}

#[test]
fn payment_connection_requires_current_checkout_and_merchant_scope() {
    let order = json!({"deploymentId":"tenant","ownerId":"owner","environment":"sandbox","id":"order","connectionId":"app","merchantId":"seller"});
    let tx = Records {
        deployment: "tenant",
        state: RefCell::new(
            json!({"records":{"checkout":{"order":order}},"connections":{"app":{"deploymentId":"tenant","ownerId":"owner","environment":"sandbox","id":"app","state":"connected","credentialReference":"tenant/secret","merchantId":"seller"}}}),
        ),
    };
    assert_eq!(tx.payment_connection(&order).unwrap()["id"], "app");
    let mut stale = order.clone();
    stale["reference"] = json!("new");
    assert_eq!(tx.payment_connection(&stale), Err(Error::StaleRevision));
    for (field, value) in [
        ("id", "other"),
        ("deploymentId", "other"),
        ("merchantId", "other"),
        ("ownerId", "other"),
        ("environment", "live"),
        ("credentialReference", ""),
        ("state", "disconnected"),
    ] {
        let old = tx.state.borrow()["connections"]["app"][field].clone();
        tx.state.borrow_mut()["connections"]["app"][field] = json!(value);
        assert_eq!(tx.payment_connection(&order), Err(Error::ForeignScope));
        tx.state.borrow_mut()["connections"]["app"][field] = old;
    }
}

#[test]
fn merchant_verification_requires_stored_payment_and_pinned_connection() {
    let payment = json!({"deploymentId":"tenant","ownerId":"owner","environment":"sandbox","id":"payment","connectionId":"app","merchantId":"seller","providerOrderId":"O-1","checkoutId":"order","updatedAt":"2025-01-01T00:00:00.000Z","state":"completed"});
    let order = json!({"deploymentId":"tenant","ownerId":"owner","environment":"sandbox","id":"order","connectionId":"app","merchantId":"seller","providerOrderId":"O-1","state":"completed"});
    let connection = json!({"deploymentId":"tenant","ownerId":"owner","environment":"sandbox","id":"app","state":"connected","credentialReference":"tenant/test","merchantId":"seller","revision":2});
    let tx = Records {
        deployment: "tenant",
        state: RefCell::new(
            json!({"records":{"payment":{"payment":payment},"checkout":{"order":order}},"connections":{"app":connection},"audits":[]}),
        ),
    };
    let mut forged = payment.clone();
    forged["merchantId"] = json!("foreign");
    assert!(tx.record_verified_payment(&forged).is_err());
    tx.state.borrow_mut()["connections"]["app"]["merchantId"] = json!("other");
    assert!(tx.record_verified_payment(&payment).is_err());
    assert_eq!(tx.state.borrow()["audits"], json!([]));
    tx.state.borrow_mut()["connections"]["app"] = connection;
    tx.record_verified_payment(&payment).unwrap();
    assert_eq!(tx.state.borrow()["connections"]["app"]["revision"], 3);
    assert_eq!(tx.state.borrow()["connections"]["app"]["state"], "verified");
    assert_eq!(
        tx.state.borrow()["audits"][0]["action"],
        "paypal.payment_verified"
    );
    tx.state.borrow_mut()["connections"]["app"]["state"] = json!("action_required");
    tx.record_verified_payment(&payment).unwrap();
    assert_eq!(
        tx.state.borrow()["connections"]["app"]["state"],
        "action_required"
    );
}

impl Records<'_> {
    /// Archived connections continue receiving events until disconnected.
    pub fn webhook_connection(&self, id: &str) -> Result<Option<V>> {
        let state = self.state.borrow();
        let Some(row) = state["connections"].get(id) else {
            return Ok(None);
        };
        self.validate(row, id)?;
        if row["state"] == "disconnected"
            || !row["webhookId"].as_str().is_some_and(|s| !s.is_empty())
        {
            return Ok(None);
        }
        Ok(Some(row.clone()))
    }
    /// Require the same revision and credentials used to authenticate the payload.
    pub fn check_webhook_connection(&self, row: &V) -> Result<()> {
        let id = row["id"].as_str().ok_or(Error::InvalidRecord)?;
        if self.webhook_connection(id)?.as_ref() != Some(row) {
            return Err(Error::StaleRevision);
        }
        Ok(())
    }
}

#[test]
fn webhook_scope_replay_and_rotation() {
    use ubeeq_commerce::webhook::{Receipt, accept_verified};
    let app = json!({"id":"app","deploymentId":"tenant","ownerId":"owner","environment":"sandbox","state":"connected","webhookId":"WH","revision":1});
    let tx = Records {
        deployment: "tenant",
        state: RefCell::new(json!({"connections":{"app":app},"records":{},"uniques":{}})),
    };
    let now = time::OffsetDateTime::UNIX_EPOCH;
    let raw = r#"{"id":"EV", "event_type":"PAYMENT.CAPTURE.COMPLETED"}"#;
    tx.check_webhook_connection(&app).unwrap();
    assert_eq!(accept_verified(&tx, &app, raw, now), Ok(Receipt::Accepted));
    assert_eq!(accept_verified(&tx, &app, raw, now), Ok(Receipt::Duplicate));
    let events = tx.list("event").unwrap();
    let jobs = tx.list("job").unwrap();
    assert_eq!((events.len(), jobs.len()), (1, 1));
    assert_eq!(events[0]["payload"], raw);
    assert_eq!(events[0]["payloadExpiresAt"], "1970-01-31T00:00:00.000Z");
    assert_eq!(jobs[0]["referenceId"], events[0]["id"]);
    assert_eq!(jobs[0]["kind"], "event");
    assert_eq!(tx.list("entitlement").unwrap().len(), 0);
    tx.state.borrow_mut()["connections"]["app"]["revision"] = json!(2);
    assert_eq!(tx.check_webhook_connection(&app), Err(Error::StaleRevision));
    tx.state.borrow_mut()["connections"]["app"]["state"] = json!("disconnected");
    assert_eq!(tx.webhook_connection("app"), Ok(None));
    tx.state.borrow_mut()["connections"]["app"]["deploymentId"] = json!("other");
    assert_eq!(tx.webhook_connection("app"), Err(Error::ForeignScope));
}

impl Records<'_> {
    /// Fence the original credential snapshot and publish the merchant binding,
    /// pending checkout and completed job under the same state revision.
    pub fn complete_creation(
        &self,
        work: &ubeeq_commerce::creation::Work,
        app: &V,
        result: &V,
        now: time::OffsetDateTime,
    ) -> Result<()> {
        if self.payment_connection(work.order())? != *app {
            return Err(Error::StaleRevision);
        }
        let id = app["id"].as_str().ok_or(Error::InvalidRecord)?;
        if !app["merchantId"].is_null() && app["merchantId"] != result["merchantId"] {
            return Err(Error::ForeignScope);
        }
        work.complete(self, result, now)?;
        if app["merchantId"].is_null() {
            let mut state = self.state.borrow_mut();
            let revision = app["revision"]
                .as_u64()
                .filter(|n| *n < 9_007_199_254_740_991)
                .ok_or(Error::InvalidRecord)?;
            let at = now
                .format(&time::format_description::well_known::Rfc3339)
                .map_err(|_| Error::InvalidRecord)?;
            state["connections"][id]["merchantId"] = result["merchantId"].clone();
            state["connections"][id]["revision"] = json!(revision + 1);
            state["audits"].as_array_mut().ok_or(Error::InvalidRecord)?.push(json!({"connectionId":id,"at":at,"actorId":"checkout-worker","action":"paypal.merchant_bound"}));
        }
        Ok(())
    }
}

#[cfg(test)]
mod creation_tests {
    use super::*;
    use time::{Duration, OffsetDateTime};
    use ubeeq_commerce::creation::{claim, enqueue};

    fn fixture() -> Records<'static> {
        let order = json!({"id":"o","deploymentId":"tenant","ownerId":"owner","environment":"sandbox","customerId":"customer","amountMinor":1000,"currency":"USD","offerVersionId":"version","reference":"stable","captureRequestId":"capture","connectionId":"app","state":"creating","createdAt":"1970-01-01T00:00:00.000Z"});
        let offer = json!({"id":"version","deploymentId":"tenant","ownerId":"owner","environment":"sandbox","connectionId":"app","currency":"USD"});
        let app = json!({"id":"app","deploymentId":"tenant","ownerId":"owner","environment":"sandbox","state":"connected","credentialReference":"tenant/test","revision":1});
        let tx = Records {
            deployment: "tenant",
            state: RefCell::new(
                json!({"records":{"checkout":{"o":order},"offer":{"version":offer}},"connections":{"app":app},"audits":[],"uniques":{}}),
            ),
        };
        assert!(enqueue(&tx, &order, "1970-01-01T00:00:00.000Z").unwrap());
        assert!(!enqueue(&tx, &order, "1970-01-01T00:00:00.000Z").unwrap());
        tx
    }
    #[test]
    fn interrupted_create_fences_lease_and_credentials() {
        let tx = fixture();
        let now = OffsetDateTime::UNIX_EPOCH;
        let lost = claim(&tx, "first", now).unwrap().unwrap();
        assert!(claim(&tx, "second", now).unwrap().is_none());
        let later = now + Duration::minutes(6);
        let work = claim(&tx, "second", later).unwrap().unwrap();
        assert_eq!(work.order()["reference"], lost.order()["reference"]);
        let app = tx.payment_connection(work.order()).unwrap();
        let mut response = json!({"orderId":"O-1","merchantId":"seller","approvalUrl":"https://www.paypal.com/approve"});
        assert_eq!(
            tx.complete_creation(&work, &app, &response, later),
            Err(Error::InvalidRecord)
        );
        response["approvalUrl"] = json!("https://sandbox.paypal.com/approve");
        assert_eq!(
            tx.complete_creation(&lost, &app, &response, later),
            Err(Error::StaleRevision)
        );
        tx.state.borrow_mut()["connections"]["app"]["revision"] = json!(2);
        assert_eq!(
            tx.complete_creation(&work, &app, &response, later),
            Err(Error::StaleRevision)
        );
        assert_eq!(
            tx.get("checkout", "o").unwrap().unwrap()["state"],
            "creating"
        );
        assert!(tx.state.borrow()["audits"].as_array().unwrap().is_empty());
        let fresh = tx.payment_connection(work.order()).unwrap();
        tx.complete_creation(&work, &fresh, &response, later)
            .unwrap();
        let order = tx.get("checkout", "o").unwrap().unwrap();
        assert_eq!(order["state"], "pending");
        assert_eq!(
            tx.payment_connection(&order).unwrap()["merchantId"],
            "seller"
        );
        assert_eq!(
            tx.state.borrow()["audits"][0]["action"],
            "paypal.merchant_bound"
        );
        assert!(tx.list("entitlement").unwrap().is_empty());
        assert!(claim(&tx, "third", later).unwrap().is_none());
    }
    #[test]
    fn uncertain_creation_moves_to_review_after_the_retry_window() {
        let tx = fixture();
        let now = OffsetDateTime::UNIX_EPOCH;
        let work = claim(&tx, "first", now).unwrap().unwrap();
        work.retry(&tx, now).unwrap();
        let later = now + Duration::hours(6);
        assert!(claim(&tx, "second", later).unwrap().is_none());
        assert_eq!(
            tx.get("checkout", "o").unwrap().unwrap()["state"],
            "needs_review"
        );
        assert_eq!(
            tx.list("audit").unwrap()[0]["reason"],
            "provider_create_idempotency_window_elapsed"
        );
        assert!(claim(&tx, "third", later).unwrap().is_none());
        assert_eq!(tx.list("audit").unwrap().len(), 1);
    }
}

#[cfg(feature = "management")]
impl Records<'_> {
    pub fn creator_history(&self, manager: &ubeeq_commerce::management::Manager<'_>) -> Result<V> {
        let state = self.state.borrow();
        manager.with_connections(self, &state["connections"], &state["audits"])
    }
}

#[cfg(feature = "management")]
impl Records<'_> {
    pub fn publish_offer(
        &self,
        manager: &ubeeq_commerce::management::Manager<'_>,
        command: &V,
        now: time::OffsetDateTime,
    ) -> Result<ubeeq_commerce::management::publication::Response> {
        let connections = self.state.borrow()["connections"].clone();
        manager.publish(self, &connections, command, now)
    }
}

#[cfg(feature = "management")]
impl Records<'_> {
    pub fn publication_connection(
        &self,
        manager: &ubeeq_commerce::management::Manager<'_>,
        command: &V,
    ) -> Result<ubeeq_commerce::management::publication::Response> {
        let state = self.state.borrow();
        manager.payment_connection(self, &state["connections"], command)
    }
}

#[cfg(feature = "management")]
mod connections;

#[cfg(all(test, feature = "management"))]
#[test]
fn maintenance_only_expires_matching_temporary_rows_and_their_keys() {
    use ubeeq_commerce::queue::maintenance::schedule;
    let now = time::OffsetDateTime::from_unix_timestamp(1773483630).unwrap();
    let tx = Records {
        deployment: "tenant",
        state: RefCell::new(json!({"records":{},"uniques":{}})),
    };
    let base = json!({"ownerId":"system","environment":"live","deploymentId":"tenant","id":"same","createdAt":"2025-03-13T10:20:30.000Z"});
    let mut rate = base.clone();
    rate["windowAt"] = json!("2026-03-13T10:20:29.999Z");
    let mut claim = base.clone();
    claim["expiresAt"] = json!("2026-03-14T10:20:30.000Z");
    let mut current = rate.clone();
    current["id"] = json!("current");
    current["windowAt"] = json!("2026-03-13T10:20:30.000Z");
    for (kind, row) in [("rate", &rate), ("claim", &claim), ("audit", &base)] {
        tx.insert(kind, row, Some("key")).unwrap();
    }
    tx.insert("rate", &current, Some("current")).unwrap();
    schedule(&tx, now, true).unwrap();
    assert_eq!(tx.list("rate").unwrap(), [current]);
    assert_eq!(tx.list("audit").unwrap(), [base]);
    assert!(tx.list("claim").unwrap().is_empty());
    assert_eq!(
        tx.state.borrow()["uniques"],
        json!({"audit:key":"same","rate:current":"current"})
    );
    for (field, value) in [
        ("ownerId", "another"),
        ("deploymentId", "foreign"),
        ("environment", "sandbox"),
    ] {
        let mut invalid = rate.clone();
        invalid[field] = json!(value);
        tx.state.borrow_mut()["records"]["rate"]["same"] = invalid;
        assert_eq!(schedule(&tx, now, false), Err(Error::ForeignScope));
        assert!(tx.state.borrow()["records"]["rate"]["same"].is_object());
    }
}
