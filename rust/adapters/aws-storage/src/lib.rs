//! Recoverable, conditional S3 direct uploads. Caller scopes are restrictions;
//! derive them from current trusted ownership, never from an upload identifier.
//! There is no product policy, quota decision or in-memory authoritative state.
pub mod delivery;
pub mod document;
pub mod native;
#[cfg(feature = "originals")]
pub mod originals;
pub mod reads;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use document::Document;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, future::Future};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Debug)]
pub struct Error {
    pub message: String,
    pub name: String,
    pub status: Option<u16>,
}
impl Error {
    pub fn remote(
        message: impl Into<String>,
        name: impl Into<String>,
        status: Option<u16>,
    ) -> Self {
        Self {
            message: message.into(),
            name: name.into(),
            status,
        }
    }
    pub fn protocol(message: impl Into<String>) -> Self {
        Self::remote(message, "Error", None)
    }
    pub fn to_json(&self) -> Value {
        json!({"message":self.message,"name":self.name,"status":self.status})
    }
    fn missing(&self) -> bool {
        self.name == "NotFound" || self.status == Some(404)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Scope {
    pub cell_id: String,
    pub creator_id: String,
}
#[derive(Clone, Debug, Default)]
pub struct Head {
    pub version_id: Option<String>,
    pub content_length: Option<i64>,
    pub content_type: Option<String>,
    pub checksum_sha256: Option<String>,
    pub metadata: HashMap<String, String>,
    pub last_modified: Option<OffsetDateTime>,
}
#[derive(Clone, Debug)]
pub struct Put {
    pub bucket: String,
    pub key: String,
    pub content_type: String,
    pub length: u64,
    pub checksum_sha256: String,
    pub metadata: HashMap<String, String>,
}
impl Put {
    pub fn to_json(&self, seal: bool) -> Value {
        let mut v = json!({"Bucket":self.bucket,"Key":self.key,"ContentLength":self.length,"ContentType":self.content_type,"IfNoneMatch":"*","ChecksumSHA256":self.checksum_sha256,"Metadata":self.metadata});
        if seal {
            v["Body"] = json!([]);
        }
        v
    }
}
pub trait S3: Sync {
    fn presign(
        &self,
        put: &Put,
        expires_in: u64,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<String>> + Send;
    fn head(&self, bucket: &str, key: &str) -> impl Future<Output = Result<Head>> + Send;
    fn put_seal(&self, put: &Put) -> impl Future<Output = Result<()>> + Send;
}
#[derive(Clone, Debug)]
pub struct Initiated {
    pub upload_id: String,
    pub object: Document,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub expires_at: String,
}
impl Initiated {
    pub fn to_json(&self) -> Value {
        json!({"uploadId":self.upload_id,"object":self.object.value(),"parts":[{"partNumber":1,"url":self.url,"headers":self.headers,"expiresAt":self.expires_at}],"expiresAt":self.expires_at})
    }
}
pub struct UploadAdapter<B> {
    backend: B,
    bucket: String,
    cell: Option<String>,
}
fn hash(bytes: impl AsRef<[u8]>) -> String {
    Sha256::digest(bytes.as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn safe(n: &Value) -> Option<u64> {
    n.as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0. && *n <= 9_007_199_254_740_991.)
        .map(|v| v as u64)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn text<'a>(v: &'a Value, message: &str) -> Result<&'a str> {
    v.as_str().ok_or_else(|| Error::protocol(message))
}
fn js_space(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn within(key: &str, prefix: &str) -> bool {
    ubeeq_storage::is_object_key_within_prefix(key, prefix)
}
fn checksum(s: &str) -> String {
    if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        let bytes = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect::<Vec<_>>();
        STANDARD.encode(bytes)
    } else {
        s.into()
    }
}
fn checksum_valid(s: &str) -> bool {
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || (s.len() == 44
            && s.ends_with('=')
            && s.as_bytes()[..43]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(b)))
}
fn stamp(at: OffsetDateTime) -> Result<String> {
    let at = at.to_offset(time::UtcOffset::UTC);
    let whole = at
        .replace_nanosecond(0)
        .map_err(|e| Error::protocol(e.to_string()))?
        .format(&Rfc3339)
        .map_err(|e| Error::protocol(e.to_string()))?;
    Ok(format!(
        "{}.{:03}Z",
        whole.trim_end_matches('Z'),
        at.millisecond()
    ))
}
fn decode_id(id: &str) -> Result<Document> {
    // Buffer.from(base64url) accepts both alphabets, ignores non-alphabet bytes,
    // stops at padding and ignores incomplete final bits. Keep old capabilities
    // readable; object/cell/Creator checks below remain mandatory.
    let mut bytes = Vec::new();
    let mut bits = 0u32;
    let mut width = 0u32;
    for b in id.bytes() {
        if b == b'=' {
            break;
        }
        let n = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(n);
        width += 6;
        if width >= 8 {
            width -= 8;
            bytes.push((bits >> width) as u8);
            bits &= (1 << width) - 1;
        }
    }
    let d = Document::parse(&String::from_utf8_lossy(&bytes))
        .map_err(|_| Error::protocol("AWS direct upload identifier is invalid."))?;
    if !truthy(&d["bucket"]) || !truthy(&d["key"]) || !truthy(&d["contentType"]) {
        return Err(Error::protocol("AWS direct upload identifier is invalid."));
    }
    Ok(d)
}
impl<B: S3> UploadAdapter<B> {
    pub fn new(backend: B, bucket: String, cell: Option<String>) -> Self {
        Self {
            backend,
            bucket,
            cell: cell.filter(|c| !c.is_empty()),
        }
    }
    fn cell(&self, key: &str) -> Result<()> {
        if let Some(cell) = &self.cell
            && !within(key, &format!("cells/{cell}/"))
        {
            return Err(Error::protocol(format!(
                "Object key is not scoped to cell {cell}"
            )));
        }
        Ok(())
    }
    fn owned(&self, o: &Document, scope: &Scope) -> Result<()> {
        let key = o["key"].as_str().unwrap_or("");
        if !within(
            key,
            &format!("cells/{}/creators/{}/", scope.cell_id, scope.creator_id),
        ) {
            return Err(Error::protocol(format!(
                "Object key is not scoped to creator {} in cell {}",
                scope.creator_id, scope.cell_id
            )));
        }
        self.cell(key)
    }
    pub async fn initiate(
        &self,
        mut object: Document,
        expires_at: &str,
        multipart: bool,
        now: OffsetDateTime,
    ) -> Result<Initiated> {
        if multipart {
            return Err(Error::protocol(
                "Multipart uploads require a dedicated multipart adapter.",
            ));
        }
        let expiry = OffsetDateTime::parse(expires_at, &Rfc3339)
            .map_err(|_| Error::protocol("AWS direct upload expiry must be in the future."))?;
        let millis = |t: OffsetDateTime| t.unix_timestamp_nanos() / 1_000_000;
        if millis(expiry) <= millis(now) {
            return Err(Error::protocol(
                "AWS direct upload expiry must be in the future.",
            ));
        }
        let key = text(&object["key"], "AWS direct upload identifier is invalid.")?.to_owned();
        self.cell(&key)?;
        let sum = object["checksum"]
            .as_str()
            .filter(|s| checksum_valid(s))
            .ok_or_else(|| {
                Error::protocol("AWS direct uploads require a SHA-256 checksum before initiation.")
            })?
            .to_owned();
        let size = safe(&object["byteLength"]);
        let content_type = object["contentType"].as_str().unwrap_or("").to_owned();
        if size.is_none() || content_type.trim_matches(js_space).is_empty() {
            return Err(Error::protocol(
                "AWS direct uploads require an exact byte length and content type.",
            ));
        }
        object.set("checksum", json!(sum));
        object.set("bucket", json!(self.bucket));
        object.set("scope", object["scope"].clone());
        let size = size.unwrap();
        let encoded = checksum(&sum);
        let scope = text(&object["scope"], "An object access scope is required.")?.to_owned();
        let put = Put {
            bucket: self.bucket.clone(),
            key,
            content_type: content_type.clone(),
            length: size,
            checksum_sha256: encoded.clone(),
            metadata: HashMap::from([
                ("checksum".into(), sum.clone()),
                ("scope".into(), scope.clone()),
                ("byteLength".into(), size.to_string()),
            ]),
        };
        let seconds = ((millis(expiry) - millis(now)) / 1000).clamp(1, 900) as u64;
        let url = self.backend.presign(&put, seconds, now).await?;
        let headers = HashMap::from([
            ("content-type".into(), content_type),
            ("if-none-match".into(), "*".into()),
            ("x-amz-checksum-sha256".into(), encoded),
            ("x-amz-meta-checksum".into(), sum),
            ("x-amz-meta-scope".into(), scope),
            ("x-amz-meta-bytelength".into(), size.to_string()),
        ]);
        Ok(Initiated {
            upload_id: URL_SAFE_NO_PAD.encode(object.stringify()),
            object,
            url,
            headers,
            expires_at: expires_at.into(),
        })
    }
    pub async fn complete(
        &self,
        scope: &Scope,
        id: &str,
        sum: &str,
        size: u64,
    ) -> Result<Document> {
        let mut object = decode_id(id)?;
        self.owned(&object, scope)?;
        if object["bucket"] != self.bucket
            || safe(&object["byteLength"]) != Some(size)
            || object["checksum"] != sum
        {
            return Err(Error::protocol(
                "AWS upload completion differs from the issued request.",
            ));
        }
        let key = text(&object["key"], "AWS direct upload identifier is invalid.")?;
        let head = self.backend.head(&self.bucket, key).await?;
        if !head.version_id.as_ref().is_some_and(|s| !s.is_empty())
            || head.content_length.and_then(|v| u64::try_from(v).ok()) != Some(size)
            || head.content_type.as_ref().map(|s| json!(s))
                != object.value().get("contentType").cloned()
            || head.metadata.get("checksum").map(String::as_str) != Some(sum)
            || head.metadata.get("scope").map(|s| json!(s)) != object.value().get("scope").cloned()
            || head.metadata.get("bytelength") != Some(&size.to_string())
            || head.checksum_sha256.as_deref() != Some(checksum(sum).as_str())
        {
            return Err(Error::protocol(
                "AWS upload completion did not match the signed object checksum, size, type, scope, or version.",
            ));
        }
        object.remove("writtenAt");
        object.set("versionId", json!(head.version_id.unwrap()));
        if let Some(at) = head.last_modified {
            object.set("writtenAt", json!(stamp(at)?));
        }
        Ok(object)
    }
    pub async fn recover_completion(
        &self,
        scope: &Scope,
        id: &str,
        sum: &str,
        size: u64,
    ) -> Result<Option<Document>> {
        match self.complete(scope, id, sum, size).await {
            Ok(o) => Ok(Some(o)),
            Err(e) if e.missing() => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub async fn seal(&self, scope: &Scope, id: &str) -> Result<Value> {
        let object = decode_id(id)?;
        self.owned(&object, scope)?;
        let size = safe(&object["byteLength"]);
        if object["bucket"] != self.bucket || !truthy(&object["checksum"]) || size.is_none() {
            return Err(Error::protocol(
                "Upload sealing requires the exact issued object.",
            ));
        }
        let size = size.unwrap();
        let key = text(&object["key"], "AWS direct upload identifier is invalid.")?;
        let sum = text(
            &object["checksum"],
            "Upload sealing requires the exact issued object.",
        )?;
        let seal_hash = hash(
            json!([
                object["bucket"],
                object["key"],
                size,
                object["checksum"],
                object["contentType"],
                object["scope"]
            ])
            .to_string(),
        );
        let empty = hash([]);
        let mut last_error = None;
        for _ in 0..3 {
            let head = match self.backend.head(&self.bucket, key).await {
                Ok(h) => Some(h),
                Err(e) if e.missing() => None,
                Err(e) => return Err(e),
            };
            if let Some(h) = head {
                if h.metadata
                    .get("ubeeq-upload-seal")
                    .is_some_and(|s| !s.is_empty())
                {
                    if h.metadata.get("ubeeq-upload-seal") != Some(&seal_hash)
                        || h.content_length != Some(0)
                        || h.content_type.as_deref() != Some("application/octet-stream")
                        || h.metadata.get("scope").map(String::as_str) != Some("private")
                        || h.checksum_sha256.as_deref() != Some(checksum(&empty).as_str())
                        || !h.version_id.as_ref().is_some_and(|s| !s.is_empty())
                        || h.last_modified.is_none()
                    {
                        return Err(Error::protocol(
                            "Physical upload seal requires reconciliation.",
                        ));
                    }
                    let version = h.version_id.unwrap();
                    let at = stamp(h.last_modified.unwrap())?;
                    let proof = hash(json!([self.bucket, key, version, seal_hash]).to_string());
                    return Ok(
                        json!({"state":"sealed","proofId":proof,"closedAt":at,"retainedFence":{"bucket":self.bucket,"key":key,"versionId":version,"contentType":"application/octet-stream","byteLength":0,"checksum":empty,"scope":"private","writtenAt":at}}),
                    );
                }
                return Ok(
                    json!({"state":"completed","object":self.complete(scope,id,sum,size).await?.value()}),
                );
            }
            let put = Put {
                bucket: self.bucket.clone(),
                key: key.into(),
                length: 0,
                content_type: "application/octet-stream".into(),
                checksum_sha256: checksum(&empty),
                metadata: HashMap::from([
                    ("ubeeq-upload-seal".into(), seal_hash.clone()),
                    ("scope".into(), "private".into()),
                    ("checksum".into(), empty.clone()),
                    ("bytelength".into(), "0".into()),
                ]),
            };
            if let Err(e) = self.backend.put_seal(&put).await {
                if e.status == Some(403) {
                    return Err(e);
                }
                last_error = Some(e);
            }
        }
        Err(last_error
            .unwrap_or_else(|| Error::protocol("Physical upload seal could not be verified.")))
    }
}
