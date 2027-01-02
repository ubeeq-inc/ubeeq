//! Contract oracle. Only synthetic, offline requests reach this program.
#[path = "../tests/support/mod.rs"]
mod support;
use serde_json::{Value, json};
use support::*;
use ubeeq_youtube::*;

async fn execute(test: &Value, transport: &Mock, source: &mut Local) -> Result<Value, Error> {
    let client = Client::with_transport(transport);
    let size = test["size"].as_u64().ok_or(Code::InvalidInput)?;
    let session = Session::parse(SESSION)?;
    match test["action"].as_str() {
        Some("start") => {
            let metadata =
                serde_json::from_value(test["metadata"].clone()).map_err(|_| Code::InvalidInput)?;
            let session = client
                .initiate(
                    TOKEN,
                    size,
                    test["mime"].as_str().unwrap_or_default(),
                    &metadata,
                )
                .await?;
            Ok(json!(session.expose_for_storage() == SESSION))
        }
        Some("query") => Ok(json!(client.query(TOKEN, &session, size).await?)),
        Some("transfer") => {
            let budget = Budget::new(
                test["chunkBytes"].as_u64().unwrap_or(MAX_CHUNK as u64) as usize,
                test["maxChunks"].as_u64().unwrap_or(MAX_CHUNKS as u64) as usize,
            )?;
            client
                .transfer(TOKEN, &session, size, source, budget)
                .await
                .map(|s| json!(s))
                .map_err(|e| match e {
                    TransferError::Provider(e) => e,
                    TransferError::Host(_) => Code::InvalidInput.into(),
                })
        }
        Some("watch") => {
            let metadata =
                serde_json::from_value(test["metadata"].clone()).map_err(|_| Code::InvalidInput)?;
            let result = client.video(TOKEN, "vid_A-1").await?;
            Ok(json!(result.verify("owner", &metadata)))
        }
        _ => Err(Code::InvalidInput.into()),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    for case in cases {
        let mock = Mock::new(case["events"].as_array().unwrap().clone());
        let mut source = Local::default();
        let outcome = match execute(&case, &mock, &mut source).await {
            Ok(value) => json!({"value":value}),
            Err(e) => json!({"error":e.code,"retry":e.retry_after_seconds}),
        };
        println!(
            "{}",
            json!({"outcome":outcome,"requests":mock.trace(),"reads":source.reads,"checkpoints":source.checkpoints})
        );
    }
}
