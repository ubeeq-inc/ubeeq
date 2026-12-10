use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_instagram_recovery::{InstagramRecoveryPort, recover_instagram_publication};
struct Fixture {
    case: Value,
    calls: Vec<Value>,
    lists: usize,
    authorizations: usize,
}
impl InstagramRecoveryPort for Fixture {
    async fn authorize(&mut self, command: Value) -> Result<(), String> {
        self.authorizations += 1;
        self.calls
            .push(json!({"kind":"authorize","command":command}));
        if self.case["failAuthorizeAt"].as_u64() == Some(self.authorizations as u64) {
            return Err("fixture authorization denied".into());
        }
        Ok(())
    }
    async fn list_owned_media(
        &mut self,
        command: Value,
        cursor: Option<String>,
    ) -> Result<Value, String> {
        self.calls
            .push(json!({"kind":"list","command":command,"cursor":cursor}));
        if self.case["listError"] == true {
            return Err("fixture provider read failed".into());
        }
        let rows = self.case["pages"].as_array().unwrap();
        let row = rows[self.lists.min(rows.len() - 1)].clone();
        self.lists += 1;
        Ok(row)
    }
    async fn get_media(&mut self, command: Value) -> Result<Value, String> {
        self.calls.push(json!({"kind":"get","command":command}));
        if self.case["getError"] == true {
            return Err("fixture provider read failed".into());
        }
        Ok(self.case["media"].clone())
    }
    async fn commit(&mut self, command: Value, media: Value) -> Result<(), String> {
        self.calls
            .push(json!({"kind":"commit","command":command,"media":media}));
        if self.case["commitError"] == true {
            return Err("fixture commit ambiguous".into());
        }
        Ok(())
    }
}
async fn run_fixtures() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let cases: Vec<Value> = serde_json::from_str(&input)?;
    let mut results = Vec::new();
    for case in cases {
        let mut f = Fixture {
            case: case.clone(),
            calls: vec![],
            lists: 0,
            authorizations: 0,
        };
        let result = recover_instagram_publication(&mut f, case["input"].clone()).await;
        results.push(match result {
            Ok(value) => json!({"ok":true,"value":value,"calls":f.calls}),
            Err(error) => json!({"ok":false,"error":error,"calls":f.calls}),
        });
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
struct FixtureWake(std::thread::Thread);
impl std::task::Wake for FixtureWake {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.unpark();
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let waker = std::task::Waker::from(std::sync::Arc::new(FixtureWake(std::thread::current())));
    let mut context = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(run_fixtures());
    loop {
        match std::future::Future::poll(future.as_mut(), &mut context) {
            std::task::Poll::Ready(result) => return result,
            std::task::Poll::Pending => std::thread::park(),
        }
    }
}
