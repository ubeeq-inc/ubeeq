//! Stream a previously issued private upload. A failed or cancelled transfer
//! always requires reconciliation through the caller's durable journal.
use super::{NativeHttps, Result, Scope, is_object_key_within_prefix};
use bytes::Bytes;
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use reqwest::header::{CONTENT_LENGTH, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub type Body = BoxStream<'static, Result<Bytes>>;

pub trait AcceptStream: Sync {
    fn accept_stream(
        &self,
        id: &str,
        scope: &Scope<'_>,
        body: Body,
    ) -> impl Future<Output = Result<()>> + Send;
}

struct Grant<'a> {
    id: &'a str,
    size: u64,
    checksum: [u8; 32],
    timeout: Duration,
}

fn grant<'a>(upload: &'a Value, scope: &Scope<'_>, now_ms: i64) -> Result<Grant<'a>> {
    const INVALID: &str = "The stream must match an actual current owned upload capability.";
    let object = &upload["object"];
    let id = upload["uploadId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    let key = object["key"].as_str().ok_or(INVALID)?;
    let prefix = format!("cells/{}/creators/{}/", scope.cell_id, scope.creator_id);
    if scope.cell_id.is_empty()
        || scope.creator_id.is_empty()
        || object["scope"] != "private"
        || !is_object_key_within_prefix(key, &prefix)
    {
        return Err(INVALID.into());
    }
    let size = object["byteLength"]
        .as_f64()
        .filter(|n| n.fract() == 0. && (1.0..=9_007_199_254_740_991.).contains(n))
        .ok_or(INVALID)? as u64;
    let hex = object["checksum"]
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
        .ok_or(INVALID)?;
    let mut checksum = [0u8; 32];
    for (i, byte) in checksum.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)?;
    }
    let expiry =
        ubeeq_ecmascript_date::parse_json(upload.get("expiresAt"), &ubeeq_ecmascript_date::Utc)
            .ok()
            .flatten()
            .filter(|ms| ms.is_finite() && *ms > now_ms as f64)
            .ok_or(INVALID)?;
    let timeout = Duration::from_millis((expiry - now_ms as f64).clamp(1., 900_000.) as u64);
    Ok(Grant {
        id,
        size,
        checksum,
        timeout,
    })
}

struct Verification {
    body: Body,
    remaining: u64,
    checksum: [u8; 32],
    hash: Sha256,
    finished: Arc<AtomicBool>,
    hold_last: bool,
}
fn verify(body: Body, g: &Grant<'_>, hold_last: bool) -> (Body, Arc<AtomicBool>) {
    let finished = Arc::new(AtomicBool::new(false));
    let state = Verification {
        body,
        remaining: g.size,
        checksum: g.checksum,
        hash: Sha256::new(),
        finished: finished.clone(),
        hold_last,
    };
    let body = stream::try_unfold(Some(state), |state| async move {
        let Some(mut s) = state else { return Ok(None) };
        let mut last = None;
        while let Some(chunk) = s.body.next().await {
            let chunk = chunk?;
            s.remaining = s
                .remaining
                .checked_sub(chunk.len() as u64)
                .ok_or("Upload stream exceeds its exact byte allowance.")?;
            s.hash.update(&chunk);
            // HTTP may stop polling at Content-Length. Withhold the last
            // non-empty chunk until the producer has returned verified EOF.
            if s.hold_last && s.remaining == 0 {
                if !chunk.is_empty() {
                    last = Some(chunk);
                }
            } else {
                return Ok(Some((chunk, Some(s))));
            }
        }
        if s.remaining != 0 || s.hash.finalize().as_slice() != s.checksum {
            return Err("Upload stream does not match its precommitted size and checksum.".into());
        }
        s.finished.store(true, Ordering::Release);
        Ok(last.map(|chunk| (chunk, None)))
    })
    .boxed();
    (body, finished)
}

/// Pass a lazy stream to the adapter. The adapter must poll it through EOF.
/// Dropping the transfer cancels further reads by this future.
pub async fn write_accept<A: AcceptStream>(
    adapter: &A,
    upload: &Value,
    scope: &Scope<'_>,
    now_ms: i64,
    body: Body,
) -> Result<()> {
    let g = grant(upload, scope, now_ms)?;
    let (body, finished) = verify(body, &g, false);
    adapter.accept_stream(g.id, scope, body).await?;
    if !finished.load(Ordering::Acquire) {
        return Err("The provider did not consume and verify the complete upload stream.".into());
    }
    Ok(())
}

/// Only use an original server-owned capability. No redirects, multipart
/// emulation or response body collection. Drop the future to cancel the PUT.
pub async fn write_https(
    transport: &NativeHttps,
    upload: &Value,
    scope: &Scope<'_>,
    now_ms: i64,
    body: Body,
) -> Result<()> {
    const INVALID: &str = "A real one-part HTTPS capability or stream adapter is required; multipart is not simulated.";
    let g = grant(upload, scope, now_ms)?;
    let parts = upload["parts"]
        .as_array()
        .filter(|p| p.len() == 1)
        .ok_or(INVALID)?;
    let part = &parts[0];
    let url = reqwest::Url::parse(part["url"].as_str().ok_or(INVALID)?)?;
    if part["partNumber"].as_f64() != Some(1.)
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID.into());
    }
    let mut headers = HeaderMap::new();
    if !part["headers"].is_null() {
        for (name, value) in part["headers"].as_object().ok_or(INVALID)? {
            headers.insert(
                HeaderName::from_bytes(name.as_bytes())?,
                HeaderValue::from_str(value.as_str().ok_or(INVALID)?)?,
            );
        }
    }
    headers.insert(CONTENT_LENGTH, g.size.into());
    let (body, finished) = verify(body, &g, true);
    let response = transport
        .client
        .put(url)
        .timeout(g.timeout)
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body))
        .send()
        .await
        .map_err(|e| e.without_url())?;
    if !response.status().is_success() || !finished.load(Ordering::Acquire) {
        return Err("Stream transfer requires actual completion recovery.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grant_for_body() -> Grant<'static> {
        Grant {
            id: "id",
            size: 3,
            checksum: Sha256::digest(b"abc").into(),
            timeout: Duration::from_secs(1),
        }
    }

    #[tokio::test]
    async fn https_releases_final_bytes_only_after_verified_eof() {
        let chunks = stream::iter([
            Ok(Bytes::from_static(b"a")),
            Ok(Bytes::from_static(b"bc")),
            Ok(Bytes::new()),
        ])
        .boxed();
        let (mut body, done) = verify(chunks, &grant_for_body(), true);
        assert_eq!(body.next().await.unwrap().unwrap(), "a");
        assert!(!done.load(Ordering::Acquire));
        assert_eq!(body.next().await.unwrap().unwrap(), "bc");
        assert!(done.load(Ordering::Acquire));
        assert!(body.next().await.is_none());
    }

    #[tokio::test]
    async fn https_rejects_late_errors_overruns_short_and_corrupt_streams() {
        for chunks in [
            vec![Ok(Bytes::from_static(b"abc")), Err("aborted".into())],
            vec![Ok(Bytes::from_static(b"abc")), Ok(Bytes::from_static(b"d"))],
            vec![Ok(Bytes::from_static(b"ab"))],
            vec![Ok(Bytes::from_static(b"abd"))],
        ] {
            let (mut body, done) = verify(stream::iter(chunks).boxed(), &grant_for_body(), true);
            let mut delivered = 0;
            loop {
                match body.next().await {
                    Some(Ok(chunk)) => delivered += chunk.len(),
                    Some(Err(_)) => break,
                    None => panic!("invalid source accepted"),
                }
            }
            assert!(delivered < 3);
            assert!(!done.load(Ordering::Acquire));
        }
    }

    #[tokio::test]
    async fn invalid_parts_reject_before_reading_body() {
        let transport = NativeHttps::new().unwrap();
        let scope = Scope {
            cell_id: "one",
            creator_id: "two",
        };
        for parts in [
            json!([]),
            json!([{}, {}]),
            json!([{"partNumber":1,"url":"http://127.0.0.1"}]),
            json!([{"partNumber":2,"url":"https://127.0.0.1"}]),
        ] {
            let upload = json!({"object":{"scope":"private","key":"cells/one/creators/two/exports/owned","byteLength":3,"checksum":"a".repeat(64)},"uploadId":"owned","expiresAt":"2026-01-01T00:00:00Z","parts":parts});
            let body =
                stream::once(async { panic!("body polled before capability validation") }).boxed();
            assert!(
                write_https(&transport, &upload, &scope, 0, body)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("one-part HTTPS")
            );
        }
    }
}
