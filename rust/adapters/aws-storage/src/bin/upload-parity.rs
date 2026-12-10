//! Local scripted S3/presigner outcomes around the production adapter. Actual
//! SDK wire/signature tests qualify the separate native port.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read},
    sync::{Arc, Mutex},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ubeeq_aws_storage::{Error, Head, Put, Result, S3, Scope, UploadAdapter, document::Document};
struct State {
    steps: VecDeque<Value>,
    calls: Vec<Value>,
}
#[derive(Clone)]
struct Port(Arc<Mutex<State>>);
impl Port {
    fn call(&self, method: &str, input: Value) -> Result<Value> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(json!({"method":method,"input":input}));
        let step = s.steps.pop_front().expect("Missing scripted outcome");
        assert_eq!(step["method"], method, "Unexpected S3 operation");
        if let Some(e) = step.get("error") {
            return Err(Error::remote(
                e["message"].as_str().unwrap_or("Failure"),
                e["name"].as_str().unwrap_or("Error"),
                e["status"].as_u64().map(|n| n as u16),
            ));
        }
        Ok(step["value"].clone())
    }
}
impl S3 for Port {
    async fn presign(&self, p: &Put, expires: u64, _now: OffsetDateTime) -> Result<String> {
        self.call(
            "presign",
            json!({"request":p.to_json(false),"expiresIn":expires}),
        )
        .map(|v| v.as_str().unwrap().into())
    }
    async fn head(&self, bucket: &str, key: &str) -> Result<Head> {
        let v = self.call(
            "head",
            json!({"Bucket":bucket,"Key":key,"ChecksumMode":"ENABLED"}),
        )?;
        Ok(Head {
            version_id: v["VersionId"].as_str().map(Into::into),
            content_length: v["ContentLength"].as_i64(),
            content_type: v["ContentType"].as_str().map(Into::into),
            checksum_sha256: v["ChecksumSHA256"].as_str().map(Into::into),
            metadata: v
                .get("Metadata")
                .filter(|v| v.is_object())
                .map(|v| serde_json::from_value::<HashMap<String, String>>(v.clone()).unwrap())
                .unwrap_or_default(),
            last_modified: v["LastModified"]
                .as_str()
                .map(|s| OffsetDateTime::parse(s, &Rfc3339).unwrap()),
        })
    }
    async fn put_seal(&self, p: &Put) -> Result<()> {
        self.call("put", p.to_json(true)).map(|_| ())
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let cases: Vec<Value> = serde_json::from_str(&text)?;
    let mut out = Vec::new();
    for c in cases {
        let state = Arc::new(Mutex::new(State {
            steps: serde_json::from_value(c["steps"].clone())?,
            calls: Vec::new(),
        }));
        let adapter = UploadAdapter::new(
            Port(state.clone()),
            c["bucket"].as_str().unwrap().into(),
            c["cell"].as_str().map(Into::into),
        );
        let scope = Scope {
            cell_id: c["scope"]["cellId"].as_str().unwrap_or("").into(),
            creator_id: c["scope"]["creatorId"].as_str().unwrap_or("").into(),
        };
        let result = match c["operation"].as_str().unwrap() {
            "initiate" => adapter
                .initiate(
                    Document::parse(c["objectJSON"].as_str().unwrap())?,
                    c["expiresAt"].as_str().unwrap_or(""),
                    c["multipart"] == true,
                    OffsetDateTime::parse("2026-12-10T12:00:00.000Z", &Rfc3339)?,
                )
                .await
                .map(|v| v.to_json()),
            "complete" => adapter
                .complete(
                    &scope,
                    c["uploadId"].as_str().unwrap(),
                    c["checksum"].as_str().unwrap_or(""),
                    c["byteLength"].as_u64().unwrap_or(0),
                )
                .await
                .map(|d| d.value().clone()),
            "recover" => adapter
                .recover_completion(
                    &scope,
                    c["uploadId"].as_str().unwrap(),
                    c["checksum"].as_str().unwrap_or(""),
                    c["byteLength"].as_u64().unwrap_or(0),
                )
                .await
                .map(|d| d.map(|d| d.value().clone()).unwrap_or(Value::Null)),
            "seal" => adapter.seal(&scope, c["uploadId"].as_str().unwrap()).await,
            _ => panic!("Unknown operation"),
        };
        let s = state.lock().unwrap();
        assert!(s.steps.is_empty(), "Unconsumed outcomes for {}", c["id"]);
        out.push(match result {
            Ok(v) => json!({"ok":true,"value":v,"calls":s.calls}),
            Err(e) => json!({"ok":false,"error":e.to_json(),"calls":s.calls}),
        });
    }
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}
