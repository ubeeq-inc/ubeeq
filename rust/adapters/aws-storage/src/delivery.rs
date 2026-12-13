//! Fixed-bucket S3 download signing. This component never looks up ownership.
//! Callers must supply an authorized object and recheck access before release.
use crate::{Error, Result};
use aws_sdk_s3::{Client, presigning::PresigningConfig};
use std::time::Duration;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct PresignedDelivery {
    client: Client,
    bucket: String,
    cell: Option<String>,
}

/// The URL is a bearer capability. Avoid logging it or persisting it as evidence.
pub struct Issued {
    pub url: String,
    pub expires_at: String,
}

impl PresignedDelivery {
    /// Only trusted configuration supplies the client, physical bucket and cell.
    pub fn new(client: Client, bucket: String, cell: Option<String>) -> Self {
        Self {
            client,
            bucket,
            cell,
        }
    }

    /// Preserve the supplied RFC 3339 deadline. Like the Node adapter, the
    /// signature lifetime is rounded down and limited to one second through
    /// seven days. Callers decide whether a deadline is still admissible.
    pub async fn issue(
        &self,
        key: &str,
        version_id: Option<&str>,
        expires_at: &str,
        now: OffsetDateTime,
    ) -> Result<Issued> {
        if let Some(cell) = &self.cell
            && !ubeeq_storage::is_object_key_within_prefix(key, &format!("cells/{cell}/"))
        {
            return Err(Error::protocol(format!(
                "Object key is not scoped to cell {cell}"
            )));
        }
        let deadline = OffsetDateTime::parse(expires_at, &Rfc3339)
            .map_err(|_| Error::protocol("Invalid delivery deadline"))?;
        let seconds = (deadline - now).whole_seconds().clamp(1, 604800) as u64;
        let config = PresigningConfig::builder()
            .start_time(now.into())
            .expires_in(Duration::from_secs(seconds))
            .build()
            .map_err(|e| Error::protocol(e.to_string()))?;
        let request = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .set_version_id(version_id.map(str::to_owned))
            .presigned(config)
            .await
            .map_err(|e| Error::protocol(e.to_string()))?;
        Ok(Issued {
            url: request.uri().into(),
            expires_at: expires_at.into(),
        })
    }
}
