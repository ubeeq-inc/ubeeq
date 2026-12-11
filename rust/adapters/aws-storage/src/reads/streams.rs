//! Exact physical-version reads through the actual caller-owned S3 SDK.
//! Provider metadata is not byte-integrity, Creator or publication authority.
use super::Reader;
use crate::{Error, Result};
use aws_sdk_s3::{error::ProvideErrorMetadata, primitives::ByteStream};
use bytes::Bytes;
use serde_json::{Value, json};

/// One actual SDK response body. Bytes remain streamed rather than collected.
/// Dropping or closing this value disposes its provider body. Callers still
/// verify receipt metadata, complete byte count/checksum and current authority.
pub struct OpenedStream {
    pub object: Value,
    body: Option<ByteStream>,
}
impl OpenedStream {
    pub async fn next(&mut self) -> Result<Option<Bytes>> {
        let Some(body) = self.body.as_mut() else {
            return Ok(None);
        };
        match body.next().await {
            Some(Ok(bytes)) => Ok(Some(bytes)),
            Some(Err(error)) => {
                self.close();
                Err(Error::protocol(error.to_string()))
            }
            None => {
                self.close();
                Ok(None)
            }
        }
    }
    /// Idempotently dispose the actual body, including before any iteration.
    /// Closing a read proves no physical deletion, job outcome or usage change.
    pub fn close(&mut self) {
        self.body.take();
    }
}

impl ubeeq_storage::original_stream::ObjectStream for OpenedStream {
    type Chunk = Bytes;
    fn object(&self) -> &Value {
        &self.object
    }
    async fn next(&mut self) -> ubeeq_storage::Result<Option<Bytes>> {
        Ok(OpenedStream::next(self).await?)
    }
    fn close(&mut self) {
        OpenedStream::close(self);
    }
}

impl Reader {
    /// Validate the receipt before provider I/O, then verify chunks as consumed.
    /// Only `inspection()` after successful EOF proves complete byte integrity.
    /// This does not resolve current Creator/source ownership or safety policy.
    pub async fn open_verified_stream(
        &self,
        expected: &Value,
        maximum_bytes: u64,
    ) -> Result<ubeeq_storage::original_stream::VerifiedStream<OpenedStream>> {
        ubeeq_storage::original_stream::validate_receipt(expected, maximum_bytes)
            .map_err(|error| Error::protocol(error.to_string()))?;
        let stream = self.open_read_stream(expected).await?;
        ubeeq_storage::original_stream::VerifiedStream::new(stream, expected, maximum_bytes)
            .map_err(|error| Error::protocol(error.to_string()))
    }

    /// Preserve the original exact-version stream contract. Unlike buffered
    /// `get`, this never adopts a caller bucket, rewrites a physical key, reads
    /// the latest version, or allocates a whole-object byte vector.
    pub async fn open_read_stream(&self, input: &Value) -> Result<OpenedStream> {
        let version = input["versionId"]
            .as_str()
            .filter(|v| !v.is_empty() && *v != "null");
        if version.is_none() || input["bucket"] != self.bucket {
            return Err(Error::protocol(
                "An exact version in the configured object bucket is required.",
            ));
        }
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
        if key != requested {
            return Err(Error::protocol("An exact physical key is required."));
        }
        let response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(&key)
            .version_id(version.unwrap())
            .send()
            .await
            .map_err(|error| {
                Error::remote(
                    error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::message)
                        .map(String::from)
                        .unwrap_or_else(|| error.to_string()),
                    error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::code)
                        .unwrap_or("Error"),
                    error.raw_response().map(|r| r.status().as_u16()),
                )
            })?;
        if response.version_id() != version
            || !response
                .content_length()
                .is_some_and(|length| (0..=9_007_199_254_740_991).contains(&length))
        {
            // Dropping this unconsumed SDK response closes its actual body.
            return Err(Error::protocol(
                "Original storage did not return the exact immutable stream.",
            ));
        }
        let mut object = json!({"bucket":self.bucket,"key":key,"versionId":response.version_id(),"contentType":response.content_type().unwrap_or("application/octet-stream"),"byteLength":response.content_length(),"scope":response.metadata().and_then(|m|m.get("scope")).map(String::as_str).unwrap_or("private")});
        if let Some(checksum) = response.metadata().and_then(|m| m.get("checksum")) {
            object["checksum"] = json!(checksum);
        }
        if let Some(at) = response.last_modified() {
            let millis = at.to_millis().map_err(|e| Error::protocol(e.to_string()))?;
            let at =
                time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
                    .map_err(|e| Error::protocol(e.to_string()))?;
            object["writtenAt"] = json!(crate::stamp(at)?);
        }
        Ok(OpenedStream {
            object,
            body: Some(response.body),
        })
    }
}
