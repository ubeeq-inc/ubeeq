//! AWS clients are injected from a trusted installation. No ambient credential
//! or region lookup occurs here.
use super::*;
use aws_sdk_cloudfront as cf;
use aws_sdk_cloudfrontkeyvaluestore as kv;
use aws_sdk_s3::{self as s3, error::ProvideErrorMetadata};

pub struct Resources {
    pub account: String,
    pub bucket: String,
    pub distribution: String,
    pub store_arn: String,
    pub request_function: String,
    pub response_function: Option<String>,
}
pub struct AwsStore {
    resources: Resources,
    s3: s3::Client,
    cf: cf::Client,
    kv: kv::Client,
}
fn same_account(arn: &str, account: &str, kind: &str) -> bool {
    let mut parts = arn.splitn(6, ':');
    parts.next() == Some("arn")
        && parts
            .next()
            .is_some_and(|s| matches!(s, "aws" | "aws-cn" | "aws-us-gov"))
        && parts.next() == Some("cloudfront")
        && parts.next() == Some("")
        && parts.next() == Some(account)
        && parts
            .next()
            .and_then(|s| s.strip_prefix(kind))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}
fn associated(alias: &str, host: &str) -> bool {
    alias == host
        || alias.strip_prefix("*.").is_some_and(|suffix| {
            host.split_once('.')
                .is_some_and(|(label, rest)| !label.is_empty() && rest == suffix)
        })
}
impl AwsStore {
    pub fn new(
        resources: Resources,
        s3: s3::Client,
        cf: cf::Client,
        kv: kv::Client,
    ) -> Result<Self> {
        let r = &resources;
        if r.account.len() != 12
            || !r.account.bytes().all(|b| b.is_ascii_digit())
            || r.bucket.is_empty()
            || r.distribution.is_empty()
            || !same_account(&r.store_arn, &r.account, "key-value-store/")
            || !same_account(&r.request_function, &r.account, "function/")
            || r.response_function
                .as_ref()
                .is_some_and(|arn| !same_account(arn, &r.account, "function/"))
        {
            return Err(Error::Identity);
        }
        Ok(Self {
            resources,
            s3,
            cf,
            kv,
        })
    }
    async fn check_function(
        &self,
        behavior: &cf::types::DefaultCacheBehavior,
        arn: &str,
        event: &str,
    ) -> Result<()> {
        if !behavior.function_associations().is_some_and(|list| {
            list.items()
                .iter()
                .any(|f| f.function_arn() == arn && f.event_type().as_str() == event)
        }) {
            return Err(Error::Infrastructure);
        }
        let name = arn.rsplit('/').next().ok_or(Error::Identity)?;
        let output = self
            .cf
            .describe_function()
            .name(name)
            .stage(cf::types::FunctionStage::Live)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        let summary = output.function_summary().ok_or(Error::Infrastructure)?;
        let config = summary.function_config().ok_or(Error::Infrastructure)?;
        if !summary
            .function_metadata()
            .is_some_and(|m| m.function_arn() == arn)
            || config.runtime().as_str() != "cloudfront-js-2.0"
            || !config.key_value_store_associations().is_some_and(|list| {
                list.items()
                    .iter()
                    .any(|a| a.key_value_store_arn() == self.resources.store_arn)
            })
        {
            return Err(Error::Infrastructure);
        }
        Ok(())
    }
}
impl Store for AwsStore {
    fn account(&self) -> &str {
        &self.resources.account
    }
    async fn inspect(&self, hostname: &str, embedding: bool) -> Result<()> {
        let r = &self.resources;
        let block = self
            .s3
            .get_public_access_block()
            .bucket(&r.bucket)
            .expected_bucket_owner(&r.account)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        let b = block
            .public_access_block_configuration()
            .ok_or(Error::Infrastructure)?;
        if [
            b.block_public_acls(),
            b.block_public_policy(),
            b.ignore_public_acls(),
            b.restrict_public_buckets(),
        ]
        .into_iter()
        .any(|v| v != Some(true))
        {
            return Err(Error::Infrastructure);
        }
        let status = self
            .s3
            .get_bucket_policy_status()
            .bucket(&r.bucket)
            .expected_bucket_owner(&r.account)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        if status.policy_status().and_then(|p| p.is_public()) != Some(false) {
            return Err(Error::Infrastructure);
        }
        let output = self
            .cf
            .get_distribution_config()
            .id(&r.distribution)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        let d = output.distribution_config().ok_or(Error::Infrastructure)?;
        if !d.enabled()
            || !d
                .aliases()
                .is_some_and(|list| list.items().iter().any(|a| associated(a, hostname)))
        {
            return Err(Error::Infrastructure);
        }
        let behavior = d.default_cache_behavior().ok_or(Error::Infrastructure)?;
        let origin = d
            .origins()
            .and_then(|list| {
                list.items()
                    .iter()
                    .find(|o| o.id() == behavior.target_origin_id())
            })
            .ok_or(Error::Infrastructure)?;
        let domain = origin.domain_name();
        if !domain.starts_with(&format!("{}.s3.", r.bucket))
            || !(domain.ends_with(".amazonaws.com") || domain.ends_with(".amazonaws.com.cn"))
            || origin.origin_path().is_some_and(|s| !s.is_empty())
        {
            return Err(Error::Infrastructure);
        }
        let id = origin
            .origin_access_control_id()
            .filter(|id| !id.is_empty())
            .ok_or(Error::Infrastructure)?;
        let output = self
            .cf
            .get_origin_access_control()
            .id(id)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        let oac = output
            .origin_access_control()
            .and_then(|o| o.origin_access_control_config())
            .ok_or(Error::Infrastructure)?;
        if oac.signing_behavior().as_str() != "always"
            || oac.signing_protocol().as_str() != "sigv4"
            || oac.origin_access_control_origin_type().as_str() != "s3"
        {
            return Err(Error::Infrastructure);
        }
        self.check_function(behavior, &r.request_function, "viewer-request")
            .await?;
        if let Some(arn) = &r.response_function {
            self.check_function(behavior, arn, "viewer-response")
                .await?
        } else if embedding {
            return Err(Error::Infrastructure);
        }
        Ok(())
    }
    async fn head(&self, key: &str) -> Result<Option<(String, u64)>> {
        let response = self
            .s3
            .head_object()
            .bucket(&self.resources.bucket)
            .expected_bucket_owner(&self.resources.account)
            .key(key)
            .checksum_mode(s3::types::ChecksumMode::Enabled)
            .send()
            .await;
        match response {
            Ok(v) => Ok(Some((
                v.checksum_sha256().ok_or(Error::Drift)?.into(),
                u64::try_from(v.content_length().ok_or(Error::Drift)?).map_err(|_| Error::Drift)?,
            ))),
            Err(e)
                if e.as_service_error()
                    .is_some_and(|e| e.is_not_found() || e.code() == Some("NoSuchKey")) =>
            {
                Ok(None)
            }
            Err(_) => Err(Error::Unknown),
        }
    }
    async fn create(&self, key: &str, bytes: &[u8], mime: &str, checksum: &str) -> Result<()> {
        match self
            .s3
            .put_object()
            .bucket(&self.resources.bucket)
            .expected_bucket_owner(&self.resources.account)
            .key(key)
            .body(s3::primitives::ByteStream::from(bytes.to_vec()))
            .checksum_sha256(checksum)
            .content_type(mime)
            .cache_control("public, max-age=31536000, immutable")
            .if_none_match("*")
            .send()
            .await
        {
            Ok(_) => Ok(()),
            Err(e)
                if matches!(
                    e.as_service_error().and_then(|e| e.code()),
                    Some("PreconditionFailed" | "ConditionalRequestConflict")
                ) =>
            {
                Ok(())
            }
            Err(_) => Err(Error::Unknown),
        }
    }
    async fn version(&self) -> Result<String> {
        let result = self
            .kv
            .describe_key_value_store()
            .kvs_arn(&self.resources.store_arn)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        if result.kvs_arn() != self.resources.store_arn || result.e_tag().is_empty() {
            return Err(Error::Infrastructure);
        }
        Ok(result.e_tag().into())
    }
    async fn get(&self, key: &str) -> Result<Option<Value>> {
        match self
            .kv
            .get_key()
            .kvs_arn(&self.resources.store_arn)
            .key(key)
            .send()
            .await
        {
            Ok(v) => Ok(Some(
                serde_json::from_str(v.value()).map_err(|_| Error::Drift)?,
            )),
            Err(e)
                if e.as_service_error()
                    .is_some_and(|e| e.is_resource_not_found_exception()) =>
            {
                Ok(None)
            }
            Err(_) => Err(Error::Unknown),
        }
    }
    async fn update(&self, version: &str, values: &[(String, String)]) -> Result<()> {
        if version.is_empty() || !(1..=50).contains(&values.len()) {
            return Err(Error::Artifact);
        }
        let mut request = self
            .kv
            .update_keys()
            .kvs_arn(&self.resources.store_arn)
            .if_match(version);
        for (key, value) in values {
            request = request.puts(
                kv::types::PutKeyRequestListItem::builder()
                    .key(key)
                    .value(value)
                    .build()
                    .map_err(|_| Error::Artifact)?,
            );
        }
        request.send().await.map_err(|_| Error::Unknown)?;
        Ok(())
    }
}
