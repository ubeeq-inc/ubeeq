//! Scripted local accept port for differential chunk and error checks.
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    sync::Mutex,
};
use ubeeq_storage::{
    Result, Scope,
    upload_stream::{self, AcceptStream, Body},
};

struct Port {
    behavior: String,
    calls: Mutex<Vec<Value>>,
}
impl AcceptStream for Port {
    async fn accept_stream(&self, id: &str, scope: &Scope<'_>, mut body: Body) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(json!([id, scope.cell_id, scope.creator_id]));
        if self.behavior == "skip" {
            return Ok(());
        }
        while let Some(chunk) = body.next().await {
            let chunk = chunk?;
            self.calls.lock().unwrap().push(json!(chunk.as_ref()));
            if self.behavior == "partial" {
                return Ok(());
            }
        }
        if self.behavior == "fail" {
            return Err("lost response".into());
        }
        Ok(())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let cases: Vec<Value> = serde_json::from_str(&text)?;
    let mut results = Vec::new();
    for c in cases {
        let port = Port {
            behavior: c["behavior"].as_str().unwrap_or_default().into(),
            calls: Mutex::default(),
        };
        let scope = Scope {
            cell_id: c["cellId"].as_str().unwrap(),
            creator_id: c["creatorId"].as_str().unwrap(),
        };
        let chunks: Vec<Option<Vec<u8>>> = serde_json::from_value(c["chunks"].clone())?;
        let body = stream::iter(
            chunks
                .into_iter()
                .map(|c| c.map(Bytes::from).ok_or_else(|| "aborted".into())),
        )
        .boxed();
        let result = upload_stream::write_accept(
            &port,
            &c["upload"],
            &scope,
            c["now"].as_i64().unwrap(),
            body,
        )
        .await;
        results.push(json!({"error":result.err().map(|e|e.to_string()),"calls":port.calls.into_inner().unwrap()}));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
