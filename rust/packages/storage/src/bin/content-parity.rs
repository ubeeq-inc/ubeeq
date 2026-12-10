use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::Mutex,
};
use ubeeq_storage::{Accept, Https, Result, Scope, write_accept, write_https};
struct Port {
    calls: Mutex<Vec<Value>>,
    fail: bool,
}
impl Accept for Port {
    async fn accept(&self, id: &str, scope: &Scope<'_>, body: Vec<u8>) -> Result<()> {
        self.calls.lock().unwrap().push(json!({"method":"accept","input":{"uploadId":id,"cellId":scope.cell_id,"creatorId":scope.creator_id,"body":body,"operation":"upload_content"}}));
        if self.fail {
            return Err("Provider failure".into());
        }
        Ok(())
    }
}
impl Https for Port {
    async fn put(&self, url: &str, headers: HashMap<String, String>, body: Vec<u8>) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(json!({"method":"put","url":url,"headers":headers,"body":body}));
        if self.fail {
            return Err("Output upload requires recovery.".into());
        }
        Ok(())
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let cases: Vec<Value> = serde_json::from_str(&input)?;
    let mut output = Vec::new();
    for c in cases {
        let scope = Scope {
            cell_id: c["cellId"].as_str().unwrap_or(""),
            creator_id: c["creatorId"].as_str().unwrap_or(""),
        };
        let body = serde_json::from_value(c["body"].clone())?;
        let port = Port {
            calls: Mutex::new(Vec::new()),
            fail: c["fail"] == true,
        };
        let before = || {
            port.calls.lock().unwrap().push(json!({"method":"active"}));
            if c["closed"] == true {
                return Err("Writer closed".into());
            }
            Ok(())
        };
        let result = if c["mode"] == "accept" {
            write_accept(&port, &c["upload"], &scope, body, before).await
        } else {
            write_https(&port, &c["upload"], &scope, body, before).await
        };
        output.push(match result {Ok(())=>json!({"ok":true,"calls":port.calls.lock().unwrap().clone()}),Err(e)=>json!({"ok":false,"message":e.to_string(),"calls":port.calls.lock().unwrap().clone()})});
    }
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
