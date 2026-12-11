//! Actual S3 SDK stream qualification against an explicit loopback fixture.
//! This binary cannot select live endpoints or personal credentials.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use ubeeq_aws_storage::reads::Reader;
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let input: Value = serde_json::from_str(&text)?;
    let endpoint = input["endpoint"]
        .as_str()
        .ok_or("loopback endpoint required")?;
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
    let client = aws_sdk_s3::Client::from_conf(config);
    let mut results = Vec::new();
    for case in input["cases"].as_array().ok_or("cases required")? {
        let reader = Reader::new(
            client.clone(),
            "objects".into(),
            case["cell"].as_str().map(Into::into),
            case["prefix"].as_str().map(Into::into),
        );
        let result = run_case(&reader, case).await;
        results.push(match result {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(error) => json!({"ok":false,"error":error.to_json()}),
        });
    }
    println!("{}", json!(results));
    Ok(())
}

async fn run_case(reader: &Reader, case: &Value) -> ubeeq_aws_storage::Result<Value> {
    if case["operation"] == "inspect" {
        let maximum = case["maximumBytes"]
            .as_f64()
            .filter(|n| n.fract() == 0. && *n >= 1. && *n <= 9_007_199_254_740_991.)
            .ok_or_else(|| {
                ubeeq_aws_storage::Error::protocol(
                    "An exact original receipt and bounded byte allowance are required.",
                )
            })? as u64;
        let mut stream = reader
            .open_verified_stream(&case["object"], maximum)
            .await?;
        while stream
            .next()
            .await
            .map_err(|e| ubeeq_aws_storage::Error::protocol(e.to_string()))?
            .is_some()
        {}
        let inspected = stream.inspection().unwrap();
        return Ok(
            json!({"sizeBytes":inspected.size_bytes,"checksumSha256":inspected.checksum_sha256}),
        );
    }
    let mut stream = reader.open_read_stream(&case["object"]).await?;
    let object = stream.object.clone();
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut complete = false;
    if case["operation"] != "open-close" {
        let maximum = case["readBytes"].as_u64();
        loop {
            if maximum.is_some_and(|maximum| size >= maximum) {
                break;
            }
            match stream.next().await? {
                Some(bytes) => {
                    let take = maximum
                        .map(|maximum| (maximum - size).min(bytes.len() as u64) as usize)
                        .unwrap_or(bytes.len());
                    hash.update(&bytes[..take]);
                    size += take as u64;
                }
                None => {
                    complete = true;
                    break;
                }
            }
        }
    }
    stream.close();
    stream.close();
    // Keep this stream and its shared SDK client alive while checking close.
    // Dropping either at function/process exit must not mask a failed close.
    if stream.next().await?.is_some() {
        return Err(ubeeq_aws_storage::Error::protocol(
            "The closed provider body remained readable.",
        ));
    }
    let checksum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(json!({"object":object,"sizeBytes":size,"checksumSha256":checksum,"complete":complete}))
}
