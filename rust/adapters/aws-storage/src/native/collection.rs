//! Conditional private image storage for collection refreshes. Only the
//! trusted host may choose the physical bucket, owning scope and source ID.
use super::AwsS3;
use crate::{Error, Result, S3, Scope, checksum, hash, within};
use serde_json::Value;

fn version(id: Option<&str>) -> Result<String> {
    id.filter(|s| !s.is_empty() && s.trim() == *s && *s != "null")
        .map(str::to_owned)
        .ok_or_else(|| Error::protocol("An immutable collection image version is required."))
}

impl AwsS3 {
    /// Supply a versioned, private bucket whose writers enforce immutable
    /// keys. Keep the caller's storage lease and durable write intent until
    /// the returned version is recorded. Errors never prove absence.
    pub async fn put_collection_image(
        &self,
        bucket: &str,
        scope: &Scope,
        asset_id: &str,
        object: &Value,
        body: &[u8],
    ) -> Result<String> {
        let invalid = || Error::protocol("Invalid scoped collection image.");
        let digest = hash(body);
        let encoded = checksum(&digest);
        let prefix = format!(
            "cells/{}/creators/{}/uploads/",
            scope.cell_id, scope.creator_id
        );
        let key = format!(
            "{prefix}commerce-source-{}",
            hash(format!("{asset_id}:{digest}"))
        );
        let mime = object["contentType"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(invalid)?;
        if bucket.trim().is_empty()
            || asset_id.is_empty()
            || body.is_empty()
            || [&scope.cell_id, &scope.creator_id]
                .iter()
                .any(|s| s.contains('/') || s.trim() != s.as_str())
            || !within(&key, &prefix)
            || object["bucket"] != scope.cell_id
            || object["key"] != key
            || object["scope"] != "private"
            || object["byteLength"] != body.len()
            || object["versionId"] != digest
            || object["checksum"] != digest
        {
            return Err(invalid());
        }
        let length = body.len().to_string();
        let result = self
            .client
            .put_object()
            .bucket(bucket)
            .key(&key)
            .if_none_match("*")
            .content_type(mime)
            .content_length(body.len() as i64)
            .checksum_sha256(&encoded)
            .metadata("scope", "private")
            .metadata("checksum", &digest)
            .metadata("bytelength", &length)
            .body(body.to_vec().into())
            .send()
            .await;
        if let Ok(written) = result {
            if written.checksum_sha256().is_some_and(|s| s != encoded) {
                return Err(invalid());
            }
            return version(written.version_id());
        }
        // A replay, competing writer or lost response may leave the exact
        // object in place. Pin only a verified current version.
        let head = self
            .head(bucket, &key)
            .await
            .map_err(|_| Error::protocol("Collection image write outcome is unknown."))?;
        if head.content_length != Some(body.len() as i64)
            || head.content_type.as_deref() != Some(mime)
            || head.checksum_sha256.as_deref() != Some(encoded.as_str())
            || head.metadata.get("scope").map(String::as_str) != Some("private")
            || head.metadata.get("checksum") != Some(&digest)
            || head.metadata.get("bytelength") != Some(&length)
        {
            return Err(invalid());
        }
        version(head.version_id.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_s3::{
        Client,
        config::{BehaviorVersion, Builder, Region, retry::RetryConfig},
    };
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    fn client(server: &TcpListener) -> AwsS3 {
        AwsS3::new(Client::from_conf(
            Builder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-2"))
                .credentials_provider(aws_credential_types::Credentials::new(
                    "FIXTURE", "FIXTURE", None, None, "fixture",
                ))
                .endpoint_url(format!("http://{}", server.local_addr().unwrap()))
                .force_path_style(true)
                .retry_config(RetryConfig::disabled())
                .build(),
        ))
    }
    fn fixture() -> (Scope, Value) {
        let digest = hash(b"abc");
        let suffix = hash(format!("asset:{digest}"));
        (
            Scope {
                cell_id: "cell".into(),
                creator_id: "creator".into(),
            },
            json!({"bucket":"cell","scope":"private","contentType":"image/png","byteLength":3,
        "key":format!("cells/cell/creators/creator/uploads/commerce-source-{suffix}"),
        "versionId":digest,"checksum":digest}),
        )
    }
    fn request(server: &TcpListener) -> (TcpStream, String) {
        let (mut stream, _) = server.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            headers.push(byte[0]);
        }
        (stream, String::from_utf8(headers).unwrap().to_lowercase())
    }
    async fn put(mode: &'static str) -> Result<String> {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client(&server);
        let (scope, object) = fixture();
        let path = format!("/physical/{}", object["key"].as_str().unwrap());
        let peer = std::thread::spawn(move || {
            let (mut stream, headers) = request(&server);
            assert!(headers.starts_with(&format!("put {path}")));
            let digest = hash(b"abc");
            let encoded = checksum(&digest);
            assert!(headers.contains("if-none-match: *"));
            assert!(headers.contains("x-amz-meta-scope: private"));
            assert!(headers.contains(&format!(
                "x-amz-checksum-sha256: {}",
                encoded.to_lowercase()
            )));
            let mut bytes = [0; 3];
            stream.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"abc");
            if matches!(mode, "ok" | "null") {
                let version = if mode == "ok" { "accepted+/v1" } else { "null" };
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-version-id: {version}\r\nConnection: close\r\n\r\n").unwrap();
                return;
            }
            if mode != "lost" {
                stream.write_all(b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
            drop(stream);
            let (mut stream, headers) = request(&server);
            assert!(headers.starts_with(&format!("head {path}")));
            assert!(headers.contains("x-amz-checksum-mode: enabled"));
            if mode == "unknown" {
                stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .unwrap();
                return;
            }
            let actual = if mode == "different" {
                checksum(&hash(b"xyz"))
            } else {
                encoded
            };
            let visibility = if mode == "public" {
                "public"
            } else {
                "private"
            };
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Type: image/png\r\nx-amz-version-id: recovered+/v2\r\nx-amz-checksum-sha256: {actual}\r\nx-amz-meta-checksum: {digest}\r\nx-amz-meta-scope: {visibility}\r\nx-amz-meta-bytelength: 3\r\nConnection: close\r\n\r\n").unwrap();
        });
        let result = client
            .put_collection_image("physical", &scope, "asset", &object, b"abc")
            .await;
        peer.join().unwrap();
        result
    }

    #[tokio::test]
    async fn conditional_images_recover_only_matching_immutable_versions() {
        assert_eq!(put("ok").await.unwrap(), "accepted+/v1");
        for mode in ["lost", "replay"] {
            assert_eq!(put(mode).await.unwrap(), "recovered+/v2");
        }
        for mode in ["different", "public", "null", "unknown"] {
            assert!(put(mode).await.is_err());
        }
    }

    #[tokio::test]
    async fn foreign_or_changed_input_never_reaches_storage() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client(&server);
        let (scope, object) = fixture();
        drop(server);
        for field in [
            "bucket",
            "key",
            "scope",
            "checksum",
            "versionId",
            "byteLength",
        ] {
            let mut invalid = object.clone();
            invalid[field] = json!("foreign");
            let err = client
                .put_collection_image("physical", &scope, "asset", &invalid, b"abc")
                .await
                .unwrap_err();
            assert_eq!(err.message, "Invalid scoped collection image.");
        }
        for (asset, body) in [("other", b"abc"), ("asset", b"xyz")] {
            let err = client
                .put_collection_image("physical", &scope, asset, &object, body)
                .await
                .unwrap_err();
            assert_eq!(err.message, "Invalid scoped collection image.");
        }
    }
}
