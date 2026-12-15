use super::{Admission, Error};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

// Use the original JSON array framing. Neither changing the component order
// nor concatenating the strings is compatible with already persisted IDs.
pub(super) fn digest(fields: &[&str]) -> String {
    checksum(&serde_json::to_vec(fields).expect("strings serialize as JSON"))
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(encoded, "{byte:02x}").expect("a String can grow");
    }
    encoded
}

pub(super) fn preserved(request: &Value, saved: &Value) -> bool {
    request
        .as_object()
        .is_some_and(|fields| fields.iter().all(|(k, v)| saved.get(k) == Some(v)))
}

impl Admission<'_> {
    pub(super) fn owns(&self, row: &Value) -> bool {
        row["id"] == self.creator_id()
            && row["instanceId"] == self.intent.instance_id
            && row["subjectId"] == self.intent.actor_id
            && row["homeCellId"] == self.intent.cell_id
            && row["dataHomeRegion"] == self.intent.region
    }

    pub(super) fn check_request<E>(&self, record: &Value) -> Result<(), Error<E>> {
        if !self.owns(record)
            || record["handle"] != self.intent.handle
            || record["displayName"] != self.intent.display_name
            || record["dataHomeAssignedAt"]
                .as_str()
                .is_none_or(str::is_empty)
            || record["routingRevision"] != 1
            || ["contentAuthority", "revision", "createdAt", "updatedAt"]
                .iter()
                .any(|name| record.get(*name).is_some())
        {
            return Err(Error::InvalidCreation);
        }
        Ok(())
    }

    pub(super) fn check_receipt<E>(&self, record: &Value) -> Result<(), Error<E>> {
        let Some((key, id)) = &self.receipt else {
            return Err(Error::Reconcile);
        };
        let value = &record["value"];
        if record["id"] != *id
            || record["instanceId"] != self.intent.instance_id
            || record["homeCellId"] != self.intent.cell_id
            || record["dataHomeRegion"] != self.intent.region
            || record["namespace"] != "runtime-creator-intake"
            || record["scopeId"] != self.creator_id()
            || record["key"] != *key
            || value["schemaVersion"] != 1
            || value["actorId"] != self.intent.actor_id
            || value["creatorId"] != self.creator_id()
        {
            return Err(Error::Reconcile);
        }
        if value["handle"] != self.intent.handle
            || value["displayName"] != self.intent.display_name
            || value.get("requestFingerprint")
                != self.intent.request_fingerprint.map(Value::from).as_ref()
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn record(&self, creator: &Value, id: &str, namespace: &str, key: &str, value: Value) -> Value {
        json!({"id":id,"instanceId":self.intent.instance_id,"homeCellId":self.intent.cell_id,
            "dataHomeRegion":self.intent.region,"dataHomeAssignedAt":creator["dataHomeAssignedAt"],
            "routingRevision":creator["routingRevision"],"namespace":namespace,"scopeId":self.creator_id(),"key":key,"value":value})
    }

    pub(super) fn request_record(&self, creator: &Value) -> Option<Value> {
        let (key, id) = self.receipt.as_ref()?;
        let mut value = json!({"schemaVersion":1,"actorId":self.intent.actor_id,"creatorId":self.creator_id(),
            "handle":self.intent.handle,"displayName":self.intent.display_name});
        if let Some(digest) = self.intent.request_fingerprint {
            value["requestFingerprint"] = json!(digest);
        }
        Some(self.record(creator, id, "runtime-creator-intake", key, value))
    }

    pub(super) fn directory(&self, creator: &Value) -> Value {
        let id = format!(
            "collection-directory-{}",
            digest(&[self.intent.instance_id, self.creator_id()])
        );
        self.record(
            creator,
            &id,
            "runtime-collection-directory",
            "directory",
            json!({"schemaVersion":1,"collectionIds":[]}),
        )
    }
}
