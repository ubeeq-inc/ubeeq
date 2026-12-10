//! Original immutable source snapshots and verified byte reads. Snapshot JSON
//! is an input contract, never current actor or source-access authority. The
//! concrete store must read the actual owned records and enlist current image
//! source guards in the same accepting transaction when requested by its host.
use crate::{Error, Result, conflict, truthy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, future::Future};
use ubeeq_runtime_contracts::identity::fingerprint;

pub struct Scope<'a> {
    pub instance: &'a str,
    pub cell: &'a str,
    pub region: &'a str,
    pub creator: &'a str,
}
fn invalid(message: &str) -> Error {
    Error {
        code: Some("INVALID_TOOL_REQUEST".into()),
        status: Some(400),
        message: message.into(),
    }
}
pub fn identifier(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(invalid_identifier());
    }
    Ok(())
}
fn invalid_identifier() -> Error {
    Error {
        code: Some("INVALID_TOOL_DOCUMENT".into()),
        status: Some(400),
        message: "A valid creator-tool resource identifier is required.".into(),
    }
}
fn positive_integer(v: &Value) -> bool {
    v.as_f64()
        .is_some_and(|n| n.is_finite() && n.fract() == 0. && n > 0. && n <= 9_007_199_254_740_991.)
}
fn copy_fields(source: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|key| source.get(*key).map(|v| ((*key).into(), v.clone())))
            .collect(),
    )
}
/// Only this component can construct the intermediate validated shape. It
/// remains a factual snapshot, with no serialized readiness or permissions.
pub struct Prepared<'a> {
    snapshot: Value,
    work: Option<Value>,
    scope: Scope<'a>,
}
impl<'a> Prepared<'a> {
    pub fn begin(id: &str, asset: Option<&Value>, scope: Scope<'a>, image: bool) -> Result<Self> {
        identifier(id)?;
        let Some(asset) = asset.filter(|a| {
            a["instanceId"] == scope.instance
                && a["homeCellId"] == scope.cell
                && a["creatorId"] == scope.creator
                && a["status"] == "ready"
        }) else {
            return Err(invalid(
                "Every source must be a ready asset owned by this creator.",
            ));
        };
        let storage = asset
            .get("originalStorage")
            .filter(|v| !v.is_null())
            .unwrap_or(&asset["storage"]);
        if !truthy(&storage["key"])
            || !truthy(&storage["bucket"])
            || !truthy(&storage["versionId"])
            || !positive_integer(&storage["byteLength"])
        {
            return Err(invalid("A ready original source is required."));
        }
        if image {
            // Preserve the original short-circuit order: a foreign region does
            // not attempt to interpret malformed MIME data.
            if asset["dataHomeRegion"] != scope.region {
                return Err(invalid("An owned immutable image original is required."));
            }
            let mime = match asset.get("mimeType") {
                Some(Value::String(s)) => s.as_str(),
                None => {
                    return Err(Error::external(
                        "Cannot read properties of undefined (reading 'startsWith')",
                    ));
                }
                Some(Value::Null) => {
                    return Err(Error::external(
                        "Cannot read properties of null (reading 'startsWith')",
                    ));
                }
                _ => {
                    return Err(Error::external(
                        "asset.mimeType.startsWith is not a function",
                    ));
                }
            };
            if !mime.starts_with("image/")
                || storage["versionId"] != asset["objectVersion"]
                || storage["checksum"] != asset["checksum"]
                || storage["contentType"] != asset["mimeType"]
            {
                return Err(invalid("An owned immutable image original is required."));
            }
            let prefix = format!("cells/{}/creators/{}/", scope.cell, scope.creator);
            if !storage["key"]
                .as_str()
                .is_some_and(|key| canonical_prefix(key, &prefix))
            {
                return Err(Error::external(format!(
                    "Object key is not scoped to creator {} in cell {}",
                    scope.creator, scope.cell
                )));
            }
        }
        let mut snapshot = copy_fields(
            asset,
            &["id", "revision", "checksum", "objectVersion", "mimeType"],
        );
        snapshot["storage"] = storage.clone();
        let work = image
            .then(|| asset.get("workId").filter(|v| truthy(v)).cloned())
            .flatten();
        Ok(Self {
            snapshot,
            work,
            scope,
        })
    }
    pub fn work_id(&self) -> Option<&Value> {
        self.work.as_ref()
    }
    pub fn finish(mut self, work: Option<&Value>) -> Result<Value> {
        if self.work.is_some() {
            let Some(work) = work.filter(|w| {
                w["instanceId"] == self.scope.instance
                    && w["homeCellId"] == self.scope.cell
                    && w["creatorId"] == self.scope.creator
                    && w["status"] != "deleted"
            }) else {
                return Err(invalid("The source Work is unavailable."));
            };
            self.snapshot["work"] = copy_fields(work, &["id", "revision"]);
        }
        Ok(self.snapshot)
    }
}
fn canonical_prefix(key: &str, prefix: &str) -> bool {
    let valid = |s: &str| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c == '\\' || c == '%' || c <= '\u{001f}' || c == '\u{007f}')
            && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
    };
    let root = prefix.strip_suffix('/').unwrap_or(prefix);
    valid(key) && valid(root) && key.starts_with(&format!("{root}/"))
}
pub trait Store {
    fn current(&self, creator: &str, id: &str, image: bool) -> impl Future<Output = Result<Value>>;
}
pub struct Object {
    pub object: Value,
    pub body: Vec<u8>,
}
pub trait Storage {
    /// The ceiling is the original captured byte count. It bounds allocation;
    /// exceeding it must report the same integrity failure as an oversized body.
    fn get(&self, object: &Value, ceiling: u64) -> impl Future<Output = Result<Object>>;
}
pub struct Bytes {
    pub bytes: Vec<u8>,
    mime: Option<Value>,
}
impl Bytes {
    pub fn mime_type(&self) -> Option<&str> {
        self.mime.as_ref().and_then(Value::as_str)
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({"bytes":self.bytes});
        if let Some(mime) = &self.mime {
            v["mimeType"] = mime.clone();
        }
        v
    }
}
pub struct Sources {
    bytes: HashMap<String, Bytes>,
    order: Vec<String>,
}
impl Sources {
    pub fn get(&self, id: &str) -> Option<&Bytes> {
        self.bytes.get(id)
    }
    pub fn to_json(&self) -> Value {
        Value::Array(
            self.order
                .iter()
                .map(|id| json!([id, self.bytes[id].to_json()]))
                .collect(),
        )
    }
}
pub async fn read<S: Store, B: Storage>(store: &S, storage: &B, job: &Value) -> Result<Sources> {
    let creator = job["creatorId"]
        .as_str()
        .ok_or_else(|| Error::external("The original Creator job requires reconciliation."))?;
    let expected = job["sources"]
        .as_array()
        .ok_or_else(|| Error::external("job.sources is not iterable"))?;
    let mut result = Sources {
        bytes: HashMap::new(),
        order: Vec::new(),
    };
    for source in expected {
        let id = source["id"].as_str().ok_or_else(invalid_identifier)?;
        let current = store
            .current(creator, id, job["operation"] == "image.transform")
            .await?;
        if fingerprint(&current) != fingerprint(source) {
            return Err(conflict());
        }
        let ceiling = source["storage"]["byteLength"]
            .as_f64()
            .filter(|n| n.is_finite() && n.fract() == 0. && *n > 0. && *n <= 9_007_199_254_740_991.)
            .ok_or_else(|| invalid("A ready original source is required."))?
            as u64;
        let got = storage.get(&source["storage"], ceiling).await?;
        let digest = Sha256::digest(&got.body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        // The stored snapshot checksum, not a newly returned provider metadata
        // claim, owns integrity. Preserve the original version comparison.
        if got.body.len() as u64 != ceiling
            || source["checksum"] != digest
            || got.object["versionId"] != source["storage"]["versionId"]
        {
            return Err(integrity());
        }
        if !result.bytes.contains_key(id) {
            result.order.push(id.into());
        }
        result.bytes.insert(
            id.into(),
            Bytes {
                bytes: got.body,
                mime: source.get("mimeType").cloned(),
            },
        );
    }
    Ok(result)
}
pub fn integrity() -> Error {
    invalid("Creator-tool source integrity failed verification.")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers_keep_the_original_document_error_contract() {
        let error = identifier("invalid/id").unwrap_err();
        assert_eq!(error.code.as_deref(), Some("INVALID_TOOL_DOCUMENT"));
        assert_eq!(error.status, Some(400));
    }
    fn scope() -> Scope<'static> {
        Scope {
            instance: "instance",
            cell: "cell",
            region: "us-east-2",
            creator: "creator",
        }
    }
    fn asset() -> Value {
        json!({"id":"asset","instanceId":"instance","homeCellId":"cell","creatorId":"creator","dataHomeRegion":"us-east-2","status":"ready","revision":3,"checksum":"asset-checksum","objectVersion":"version","mimeType":"image/png","storage":{"bucket":"logical","key":"cells/cell/creators/creator/originals/asset","byteLength":3,"versionId":"version","checksum":"asset-checksum","contentType":"image/png","opaque":{"preserve":[1,2]}}})
    }
    #[test]
    fn original_storage_is_nullish_fallback_and_retains_complete_reference() {
        let mut a = asset();
        let baseline = Prepared::begin("asset", Some(&a), scope(), false)
            .unwrap()
            .finish(None)
            .unwrap();
        assert_eq!(baseline["storage"]["opaque"], json!({"preserve":[1,2]}));
        a["originalStorage"] = Value::Null;
        assert_eq!(
            Prepared::begin("asset", Some(&a), scope(), false)
                .unwrap()
                .finish(None)
                .unwrap(),
            baseline
        );
        a["originalStorage"] = json!({});
        assert_eq!(
            Prepared::begin("asset", Some(&a), scope(), false)
                .err()
                .unwrap()
                .message,
            "A ready original source is required."
        );
    }
    #[test]
    fn image_requirements_do_not_silently_become_sequence_requirements() {
        let mut a = asset();
        a["dataHomeRegion"] = json!("other-region");
        a["storage"]["checksum"] = json!("different-stored-metadata");
        assert!(Prepared::begin("asset", Some(&a), scope(), false).is_ok());
        assert_eq!(
            Prepared::begin("asset", Some(&a), scope(), true)
                .err()
                .unwrap()
                .message,
            "An owned immutable image original is required."
        );
    }
    #[test]
    fn image_work_identity_and_revision_are_part_of_original_snapshot() {
        let mut a = asset();
        a["workId"] = json!("work");
        let work = json!({"id":"work","revision":7,"instanceId":"instance","homeCellId":"cell","creatorId":"creator","status":"draft","opaque":"untouched"});
        let source = Prepared::begin("asset", Some(&a), scope(), true)
            .unwrap()
            .finish(Some(&work))
            .unwrap();
        assert_eq!(source["work"], json!({"id":"work","revision":7}));
        assert!(
            Prepared::begin("asset", Some(&a), scope(), true)
                .unwrap()
                .finish(None)
                .is_err()
        );
        a["storage"]["key"] = json!("cells/cell/creators/foreign/originals/asset");
        assert!(Prepared::begin("asset", Some(&a), scope(), true).is_err());
    }
}
