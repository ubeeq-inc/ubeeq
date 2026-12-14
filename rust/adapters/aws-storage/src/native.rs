//! Actual AWS SDK port. Clients and their credential/region/retry configuration
//! are injected by the trusted host; no environment or credentials are read here.
mod collection;
use super::{Error, Head, Put, Result, S3};
use aws_sdk_s3::{
    Client, error::ProvideErrorMetadata, presigning::PresigningConfig, primitives::ByteStream,
};
use time::OffsetDateTime;
#[derive(Clone)]
pub struct AwsS3 {
    client: Client,
}
impl AwsS3 {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}
impl S3 for AwsS3 {
    async fn presign(&self, put: &Put, expires_in: u64, now: OffsetDateTime) -> Result<String> {
        let at: std::time::SystemTime = now.into();
        let config = PresigningConfig::builder()
            .start_time(at)
            .expires_in(std::time::Duration::from_secs(expires_in))
            .build()
            .map_err(|e| Error::protocol(e.to_string()))?;
        let req = self
            .client
            .put_object()
            .bucket(&put.bucket)
            .key(&put.key)
            .content_length(put.length as i64)
            .content_type(&put.content_type)
            .if_none_match("*")
            .checksum_sha256(&put.checksum_sha256)
            .set_metadata(Some(put.metadata.clone()))
            .presigned(config)
            .await
            .map_err(|e| Error::protocol(e.to_string()))?;
        Ok(req.uri().to_string())
    }
    async fn head(&self, bucket: &str, key: &str) -> Result<Head> {
        let h = self
            .client
            .head_object()
            .bucket(bucket)
            .key(key)
            .checksum_mode(aws_sdk_s3::types::ChecksumMode::Enabled)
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
        let last_modified = h
            .last_modified()
            .map(|d| {
                d.to_millis()
                    .map_err(|e| Error::protocol(e.to_string()))
                    .and_then(|m| {
                        OffsetDateTime::from_unix_timestamp_nanos(i128::from(m) * 1_000_000)
                            .map_err(|e| Error::protocol(e.to_string()))
                    })
            })
            .transpose()?;
        Ok(Head {
            version_id: h.version_id,
            content_length: h.content_length,
            content_type: h.content_type,
            checksum_sha256: h.checksum_sha256,
            metadata: h.metadata.unwrap_or_default(),
            last_modified,
        })
    }
    async fn put_seal(&self, put: &Put) -> Result<()> {
        self.client
            .put_object()
            .bucket(&put.bucket)
            .key(&put.key)
            .content_length(0)
            .content_type(&put.content_type)
            .checksum_sha256(&put.checksum_sha256)
            .if_none_match("*")
            .set_metadata(Some(put.metadata.clone()))
            .body(ByteStream::from_static(&[]))
            .send()
            .await
            .map(|_| ())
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
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{UploadAdapter, document::Document};
    use time::format_description::well_known::Rfc3339;
    #[tokio::test]
    async fn actual_sdk_presigned_capability_binds_size_checksum_scope_and_conditional_write() {
        let config = aws_sdk_s3::config::Builder::new()
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
            .region(aws_sdk_s3::config::Region::new("us-east-2"))
            .credentials_provider(aws_credential_types::Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                Some("SYNTHETIC_SESSION".into()),
                None,
                "fixture",
            ))
            .endpoint_url("https://s3.us-east-2.amazonaws.com")
            .force_path_style(true)
            .build();
        let adapter = UploadAdapter::new(
            AwsS3::new(Client::from_conf(config)),
            "objects".into(),
            Some("cell".into()),
        );
        let object=Document::parse(&serde_json::json!({"bucket":"caller","key":"cells/cell/creators/creator/exports/object","contentType":"video/mp4","byteLength":4,"checksum":"a".repeat(64),"scope":"private"}).to_string()).unwrap();
        let result = adapter
            .initiate(
                object,
                "2026-12-10T12:15:00.000Z",
                false,
                OffsetDateTime::parse("2026-12-10T12:00:00.000Z", &Rfc3339).unwrap(),
            )
            .await
            .unwrap();
        let url = reqwest::Url::parse(&result.url).unwrap();
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(query["X-Amz-Expires"], "900");
        assert_eq!(query["X-Amz-Date"], "20261210T120000Z");
        assert!(
            url.path()
                .ends_with("/objects/cells/cell/creators/creator/exports/object")
        );
        let signed = query["X-Amz-SignedHeaders"].split(';').collect::<Vec<_>>();
        for name in [
            "content-length",
            "content-type",
            "if-none-match",
            "x-amz-checksum-sha256",
            "x-amz-meta-checksum",
            "x-amz-meta-scope",
            "x-amz-meta-bytelength",
        ] {
            assert!(
                signed.contains(&name),
                "required integrity field is unsigned: {name}; {}",
                result.url
            );
        }
        for name in signed {
            if name != "host" && name != "content-length" {
                assert!(
                    result.headers.contains_key(name),
                    "Missing actual signed header {name}: {}",
                    result.url
                );
            }
        }
    }
}
