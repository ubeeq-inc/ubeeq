//! Original fixed-bucket/cell S3 object reads with an explicit allocation ceiling.
//! The trusted host owns the client and configuration. Stored snapshot JSON and
//! provider metadata cannot select another account, bucket or cell.
use crate::{Error, Result};
use aws_sdk_s3::{Client, error::ProvideErrorMetadata};
use serde_json::{Value, json};
pub mod streams;
pub use streams::OpenedStream;
pub const LIMIT_EXCEEDED: &str = "ObjectReadLimitExceeded";
pub struct Object {
    pub object: Value,
    pub body: Vec<u8>,
}
pub struct Reader {
    client: Client,
    bucket: String,
    cell: Option<String>,
    prefix: Option<String>,
}
impl Reader {
    pub fn new(
        client: Client,
        bucket: String,
        cell: Option<String>,
        prefix: Option<String>,
    ) -> Self {
        Self {
            client,
            bucket,
            cell,
            prefix,
        }
    }
    pub async fn get(&self, input: &Value, ceiling: u64) -> Result<Object> {
        let requested = input["key"]
            .as_str()
            .ok_or_else(|| Error::protocol("An original object key is required."))?;
        let key = match &self.prefix {
            Some(prefix) if !prefix.is_empty() && !requested.starts_with(&format!("{prefix}/")) => {
                format!("{prefix}/{requested}")
            }
            _ => requested.into(),
        };
        if let Some(cell) = self.cell.as_ref().filter(|c| !c.is_empty())
            && !ubeeq_storage::is_object_key_within_prefix(&key, &format!("cells/{cell}/"))
        {
            return Err(Error::protocol(format!(
                "Object key is not scoped to cell {cell}"
            )));
        }
        let response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(&key)
            .set_version_id(
                input
                    .get("versionId")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_str().map(Into::into).ok_or_else(|| {
                            Error::protocol("An original object version is required.")
                        })
                    })
                    .transpose()?,
            )
            .send()
            .await
            .map_err(|e| {
                Error::remote(
                    e.as_service_error()
                        .and_then(ProvideErrorMetadata::message)
                        .map(String::from)
                        .unwrap_or_else(|| e.to_string()),
                    e.as_service_error()
                        .and_then(ProvideErrorMetadata::code)
                        .unwrap_or("Error"),
                    e.raw_response().map(|r| r.status().as_u16()),
                )
            })?;
        let mut object = json!({"bucket":self.bucket,"key":key,"contentType":response.content_type().unwrap_or("application/octet-stream"),"scope":response.metadata().and_then(|m|m.get("scope")).map(String::as_str).unwrap_or("private")});
        if let Some(version) = response.version_id() {
            object["versionId"] = json!(version);
        }
        if let Some(checksum) = response.metadata().and_then(|m| m.get("checksum")) {
            object["checksum"] = json!(checksum);
        }
        let mut stream = response.body;
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| Error::protocol(e.to_string()))?;
            if body.len() as u64 > ceiling || chunk.len() as u64 > ceiling - body.len() as u64 {
                return Err(Error::remote(
                    "The object body exceeds its captured byte allowance.",
                    LIMIT_EXCEEDED,
                    None,
                ));
            }
            let needed = body
                .len()
                .checked_add(chunk.len())
                .ok_or_else(|| Error::protocol("The object body could not be collected."))?;
            if needed > body.capacity() {
                // Retain amortized growth without allowing Vec's minimum or
                // geometric allocation to exceed the captured allowance.
                let capacity = body
                    .capacity()
                    .saturating_mul(2)
                    .max(8)
                    .max(needed)
                    .min(usize::try_from(ceiling).unwrap_or(usize::MAX));
                body.try_reserve_exact(capacity - body.len())
                    .map_err(|_| Error::protocol("The object body could not be collected."))?;
            }
            body.extend_from_slice(&chunk);
        }
        object["byteLength"] = json!(body.len());
        Ok(Object { object, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    async fn read(ceiling: u64) -> (Result<Object>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut byte = [0];
            while !bytes.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                bytes.push(byte[0]);
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Type: image/png\r\nx-amz-version-id: owned+version\r\nx-amz-meta-checksum: provider-metadata\r\nConnection: close\r\n\r\nabc").unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let config = aws_sdk_s3::config::Builder::new()
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
            .region(aws_sdk_s3::config::Region::new("us-east-2"))
            .credentials_provider(aws_credential_types::Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                None,
                None,
                "fixture",
            ))
            .endpoint_url(endpoint)
            .force_path_style(true)
            .build();
        let reader = Reader::new(
            Client::from_conf(config),
            "physical".into(),
            Some("cell".into()),
            None,
        );
        let result=reader.get(&json!({"bucket":"foreign-caller-bucket","key":"cells/cell/creators/creator/originals/asset","versionId":"owned+version"}),ceiling).await;
        (result, server.join().unwrap())
    }
    #[tokio::test]
    async fn sdk_reads_fixed_bucket_and_exact_version_without_trusting_metadata() {
        let (result, request) = read(3).await;
        let result = result.unwrap();
        assert_eq!(result.body, b"abc");
        assert!(result.body.capacity() <= 3);
        assert_eq!(result.object["bucket"], "physical");
        assert_eq!(result.object["versionId"], "owned+version");
        assert_eq!(result.object["checksum"], "provider-metadata");
        let mut line = request.lines().next().unwrap().split_whitespace();
        assert_eq!(line.next(), Some("GET"));
        let target =
            reqwest::Url::parse(&format!("http://fixture{}", line.next().unwrap())).unwrap();
        assert_eq!(
            target.path(),
            "/physical/cells/cell/creators/creator/originals/asset"
        );
        assert_eq!(
            target
                .query_pairs()
                .filter(|(key, _)| key == "versionId")
                .map(|(_, value)| value.into_owned())
                .collect::<Vec<_>>(),
            vec!["owned+version"]
        );
        assert_eq!(line.next(), Some("HTTP/1.1"));
    }
    #[tokio::test]
    async fn sdk_collection_cannot_exceed_the_captured_allocation_ceiling() {
        let (result, _) = read(2).await;
        assert_eq!(result.err().unwrap().name, LIMIT_EXCEEDED);
    }
}
