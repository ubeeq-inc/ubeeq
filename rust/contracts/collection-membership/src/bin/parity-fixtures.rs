use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_collection_membership::{CollectionMembershipPort, add_scoped_collection_members};
struct Fixture {
    case: Value,
    calls: Vec<Value>,
    reads: usize,
    commits: usize,
    authorizations: usize,
    last_revision: u64,
}
impl CollectionMembershipPort for Fixture {
    async fn authorize(&mut self, target: Value) -> Result<(), String> {
        self.authorizations += 1;
        self.calls.push(json!({"kind":"authorize","target":target}));
        if self.case["failAuthorizeAt"].as_u64() == Some(self.authorizations as u64) {
            return Err("fixture authorization denied".into());
        }
        Ok(())
    }
    async fn read(&mut self, target: Value) -> Result<Value, String> {
        self.calls.push(json!({"kind":"read","target":target}));
        if self.case["readError"] == true {
            return Err("fixture read failed".into());
        }
        let rows = self.case["snapshots"].as_array().unwrap();
        let row = rows[self.reads.min(rows.len() - 1)].clone();
        self.reads += 1;
        self.last_revision = ubeeq_collection_membership::revision(&row["revision"]).unwrap_or(0);
        Ok(row)
    }
    async fn compare_and_swap(&mut self, commit: Value) -> Result<Value, String> {
        self.calls.push(json!({"kind":"commit","commit":commit}));
        if self.case["commitError"] == true {
            return Err("fixture commit ambiguous".into());
        }
        let receipt = self.case["receipts"]
            .as_array()
            .and_then(|rows| rows.get(self.commits))
            .cloned()
            .unwrap_or_else(|| json!({"status":"committed","revision":self.last_revision+1}));
        self.commits += 1;
        Ok(receipt)
    }
}
async fn run_fixtures() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let cases: Vec<Value> = serde_json::from_str(&input)?;
    let mut results = Vec::new();
    for case in cases {
        let mut fixture = Fixture {
            case: case.clone(),
            calls: vec![],
            reads: 0,
            commits: 0,
            authorizations: 0,
            last_revision: 0,
        };
        let result = add_scoped_collection_members(&mut fixture, case["input"].clone()).await;
        results.push(match result {
            Ok(value) => json!({"ok":true,"value":value,"calls":fixture.calls}),
            Err(error) => json!({"ok":false,"error":error,"calls":fixture.calls}),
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
