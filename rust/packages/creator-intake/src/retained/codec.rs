use super::{Seed, SeedError, checksum};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const CHUNK_BYTES: usize = 120_000;

// Metadata digests in the original codec order the keys of scope and address.
// Never sort the payload here. Its exact UTF-8 JSON is persisted separately.
fn ordered_digest(mut descriptor: Value) -> String {
    descriptor.sort_all_objects();
    checksum(&serde_json::to_vec(&descriptor).unwrap())
}
pub(super) fn id(scope: &Value, address: &Value) -> String {
    let identity = json!([
        scope["instanceId"],
        scope["tenantId"],
        scope["creatorId"],
        address
    ]);
    format!(
        "retained-{}",
        checksum(&serde_json::to_vec(&identity).unwrap())
    )
}

// JSON.stringify enumerates canonical array-index keys first, followed by
// other own keys in insertion order. It uses JavaScript number formatting.
fn index(key: &str) -> u32 {
    key.parse::<u32>()
        .ok()
        .filter(|v| v.to_string() == key)
        .unwrap_or(u32::MAX)
}
fn stringify(value: &Value, out: &mut String) -> Result<(), SeedError> {
    match value {
        Value::Number(n) => {
            let number = n
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or(SeedError::InvalidEntity)?;
            if n.as_i128().is_some_and(|exact| number as i128 != exact) {
                return Err(SeedError::InvalidEntity);
            }
            out.push_str(ryu_js::Buffer::new().format_finite(number));
        }
        Value::Object(map) => {
            let mut entries = map.iter().collect::<Vec<_>>();
            entries.sort_by_key(|(key, _)| index(key));
            out.push('{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap());
                out.push(':');
                stringify(v, out)?;
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                stringify(item, out)?;
            }
            out.push(']');
        }
        _ => out.push_str(&serde_json::to_string(value).unwrap()),
    }
    Ok(())
}

pub(super) fn encode(
    scope: &Value,
    seed: &Seed<'_>,
    envelope: &impl Fn(&str, &str, Value) -> Value,
    fits: &impl Fn(&Value) -> bool,
    rows: &mut Vec<Value>,
) -> Result<(), SeedError> {
    // The logical ID hashes the original category/kind/key property order.
    let address = json!({"category":"entity","kind":seed.kind,"key":seed.key});
    let identity = id(scope, &address);
    let key = json!(["entity", seed.kind, seed.key]).to_string();
    let mut text = String::new();
    stringify(&seed.value, &mut text)?;
    let digest = checksum(text.as_bytes());
    let generation = ordered_digest(json!([scope, address, digest]));
    let mut header = address.clone();
    header["schemaVersion"] = json!(2);
    header["encoding"] = json!({"format":"json-utf8-inline-v1","generation":generation,"byteLength":text.len(),"checksumSha256":digest});
    header["json"] = Value::String(text);
    let mut record = envelope(&identity, &key, header);
    if fits(&record) {
        rows.push(record);
        return Ok(());
    }
    let text = record["value"]
        .as_object_mut()
        .unwrap()
        .remove("json")
        .unwrap();
    let mut parts = Vec::new();
    let mut ids = Vec::new();
    for (i, bytes) in text
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks(CHUNK_BYTES)
        .enumerate()
    {
        let id = format!(
            "retained-chunk-{}",
            ordered_digest(json!([scope, address, generation, i]))
        );
        let part = envelope(
            &id,
            &format!("physical:{id}"),
            json!({
                "schemaVersion":2,"physicalKind":"retained-json-chunk","scope":scope,"address":address,
                "generation":generation,"index":i,"byteLength":bytes.len(),"checksumSha256":checksum(bytes),"data":STANDARD.encode(bytes)
            }),
        );
        if !fits(&part) {
            return Err(SeedError::PhysicalLimit);
        }
        parts.push(part);
        ids.push(id);
    }
    record["value"]["encoding"]["format"] = json!("json-utf8-chunks-v1");
    record["value"]["encoding"]["chunkIds"] = json!(ids);
    if !fits(&record) {
        return Err(SeedError::PhysicalLimit);
    }
    rows.push(record);
    rows.extend(parts);
    Ok(())
}
