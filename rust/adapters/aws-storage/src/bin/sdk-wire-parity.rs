//! Actual SDK protocol qualification against an explicit loopback fixture only.
//! No environment, personal credentials or live provider endpoint is supported.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_aws_storage::{Scope, UploadAdapter, native::AwsS3};
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let c: Value = serde_json::from_str(&text)?;
    let endpoint = c["endpoint"].as_str().ok_or("loopback endpoint required")?;
    let url = reqwest::Url::parse(endpoint)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("explicit loopback endpoint required".into());
    }
    let config = aws_sdk_s3::config::Builder::new()
        .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
        .region(aws_sdk_s3::config::Region::new("us-east-2"))
        .credentials_provider(aws_sdk_s3::config::Credentials::new(
            "SYNTHETIC",
            "SYNTHETIC",
            None,
            None,
            "fixture",
        ))
        .endpoint_url(endpoint)
        .force_path_style(true)
        .retry_config(aws_sdk_s3::config::retry::RetryConfig::standard().with_max_attempts(1))
        .build();
    if c["operation"] == "delivery" {
        use ubeeq_aws_storage::delivery::PresignedDelivery;
        let adapter = PresignedDelivery::new(
            aws_sdk_s3::Client::from_conf(config),
            "objects".into(),
            Some("cell".into()),
        );
        let mut results = Vec::new();
        for case in c["cases"].as_array().ok_or("expected delivery fixtures")? {
            let now = time::OffsetDateTime::from_unix_timestamp_nanos(
                i128::from(case["now"].as_i64().unwrap()) * 1_000_000,
            )?;
            results.push(
                match adapter
                    .issue(
                        case["object"]["key"].as_str().unwrap(),
                        case["object"]["versionId"].as_str(),
                        case["expiresAt"].as_str().unwrap(),
                        now,
                    )
                    .await
                {
                    Ok(issued) => json!({"url":issued.url,"expiresAt":issued.expires_at}),
                    Err(e) => json!({"error":e.message}),
                },
            );
        }
        println!("{}", serde_json::to_string(&results)?);
        return Ok(());
    }
    let adapter = UploadAdapter::new(
        AwsS3::new(aws_sdk_s3::Client::from_conf(config)),
        "objects".into(),
        Some("cell".into()),
    );
    let scope = Scope {
        cell_id: "cell".into(),
        creator_id: "creator".into(),
    };
    let id = c["uploadId"]
        .as_str()
        .ok_or("fixture upload identifier required")?;
    let sum = c["checksum"].as_str().unwrap_or("");
    let result = match c["operation"].as_str().unwrap() {
        "complete" => adapter
            .complete(&scope, id, sum, 4)
            .await
            .map(|o| o.value().clone()),
        "recover" => adapter
            .recover_completion(&scope, id, sum, 4)
            .await
            .map(|o| o.map(|o| o.value().clone()).unwrap_or(Value::Null)),
        "seal" => adapter.seal(&scope, id).await,
        _ => return Err("unsupported SDK fixture operation".into()),
    };
    let output = match result {
        Ok(value) => json!({"ok":true,"value":value}),
        Err(e) => {
            json!({"ok":false,"error":if e.status.is_some(){json!({"status":e.status})}else{json!({"message":e.message})}})
        }
    };
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
