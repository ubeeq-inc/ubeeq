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
        let kind = record.kind();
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
