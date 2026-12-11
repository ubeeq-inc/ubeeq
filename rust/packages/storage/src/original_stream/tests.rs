use super::*;
use serde_json::json;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

struct TestStream {
    object: Value,
    chunks: VecDeque<Result<Vec<u8>>>,
    closes: Arc<AtomicUsize>,
    closed: bool,
    pending: bool,
}
impl ObjectStream for TestStream {
    type Chunk = Vec<u8>;
    fn object(&self) -> &Value {
        &self.object
    }
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if self.pending {
            std::future::pending::<()>().await;
        }
        self.chunks.pop_front().transpose()
    }
    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.closes.fetch_add(1, Ordering::SeqCst);
        }
    }
}
impl Drop for TestStream {
    fn drop(&mut self) {
        self.close();
    }
}
fn fixture(chunks: &[&[u8]]) -> (TestStream, Value, Arc<AtomicUsize>) {
    let bytes = chunks.concat();
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let object = json!({"bucket":"objects","key":"immutable","versionId":"version","contentType":"video/mp4","byteLength":bytes.len(),"scope":"private","checksum":hash});
    let closes = Arc::new(AtomicUsize::new(0));
    (
        TestStream {
            object: object.clone(),
            chunks: chunks.iter().map(|b| Ok(b.to_vec())).collect(),
            closes: closes.clone(),
            closed: false,
            pending: false,
        },
        object,
        closes,
    )
}

#[tokio::test]
async fn matching_count_alone_is_not_verified_eof() {
    let (raw, expected, closes) = fixture(&[b"abc"]);
    let mut stream = VerifiedStream::new(raw, &expected, 3).unwrap();
    assert!(stream.inspection().is_none());
    assert_eq!(stream.next().await.unwrap().unwrap(), b"abc");
    assert!(stream.inspection().is_none());
    assert!(stream.next().await.unwrap().is_none());
    assert_eq!(stream.inspection().unwrap().size_bytes, 3);
    assert!(stream.next().await.unwrap().is_none());
    stream.close();
    drop(stream);
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn empty_chunks_do_not_change_integrity() {
    let (raw, expected, closes) = fixture(&[b"", b"ab", b"", b"c"]);
    assert_eq!(inspect(raw, &expected, 3).await.unwrap().size_bytes, 3);
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn early_close_and_drop_cannot_mint_inspection() {
    for read in [false, true] {
        let (raw, expected, closes) = fixture(&[b"abc"]);
        let mut stream = VerifiedStream::new(raw, &expected, 3).unwrap();
        if read {
            stream.next().await.unwrap();
        }
        stream.close();
        stream.close();
        assert!(stream.inspection().is_none());
        assert!(
            stream
                .next()
                .await
                .unwrap_err()
                .to_string()
                .contains("closed")
        );
        drop(stream);
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
    let (raw, expected, closes) = fixture(&[b"abc"]);
    drop(VerifiedStream::new(raw, &expected, 3).unwrap());
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn short_extra_and_corrupt_bodies_close_without_proof() {
    for (chunks, error) in [
        (vec![b"ab".as_slice()], INTEGRITY),
        (vec![b"abc".as_slice(), b"x"], ALLOWANCE),
        (vec![b"abd".as_slice()], INTEGRITY),
    ] {
        let (mut raw, expected, closes) = fixture(&[b"abc"]);
        raw.chunks = chunks.into_iter().map(|b| Ok(b.to_vec())).collect();
        let mut stream = VerifiedStream::new(raw, &expected, 3).unwrap();
        let failure = loop {
            match stream.next().await {
                Ok(Some(_)) => {}
                other => break other.unwrap_err(),
            }
        };
        assert_eq!(failure.to_string(), error);
        assert!(stream.inspection().is_none());
        assert!(stream.next().await.is_err());
        drop(stream);
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn actual_read_failure_is_retained_and_body_released() {
    let (mut raw, expected, closes) = fixture(&[b"abc"]);
    raw.chunks
        .push_front(Err("provider stream interrupted".into()));
    let error = inspect(raw, &expected, 3).await.unwrap_err();
    assert_eq!(error.to_string(), "provider stream interrupted");
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}
#[test]
fn metadata_rejection_disposes_before_read() {
    for key in [
        "bucket",
        "key",
        "versionId",
        "contentType",
        "byteLength",
        "scope",
        "checksum",
    ] {
        let (mut raw, expected, closes) = fixture(&[b"abc"]);
        raw.object[key] = if key == "byteLength" {
            json!(4)
        } else {
            json!("foreign")
        };
        raw.pending = true;
        assert_eq!(
            VerifiedStream::new(raw, &expected, 3)
                .err()
                .unwrap()
                .to_string(),
            METADATA
        );
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn absent_provider_checksum_still_hashes_actual_bytes() {
    let (mut raw, expected, _) = fixture(&[b"abc"]);
    raw.object.as_object_mut().unwrap().remove("checksum");
    assert_eq!(
        inspect(raw, &expected, 3).await.unwrap().checksum_sha256,
        expected["checksum"]
    );
}
#[test]
fn abandoned_pending_inspection_releases_provider_body() {
    let (mut raw, expected, closes) = fixture(&[b"abc"]);
    raw.pending = true;
    let mut future = Box::pin(inspect(raw, &expected, 3));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(closes.load(Ordering::SeqCst), 0);
    drop(future);
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}
#[test]
fn invalid_receipt_and_allowance_close_even_an_already_open_stream() {
    for (field, value) in [
        ("versionId", json!("null")),
        ("byteLength", json!(0)),
        ("byteLength", json!(1.5)),
        ("checksum", json!("F".repeat(64))),
    ] {
        let (raw, mut expected, closes) = fixture(&[b"abc"]);
        expected[field] = value;
        assert_eq!(
            VerifiedStream::new(raw, &expected, 3)
                .err()
                .unwrap()
                .to_string(),
            RECEIPT
        );
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
    for maximum in [0, 2, MAX_SAFE_INTEGER + 1] {
        let (raw, expected, closes) = fixture(&[b"abc"]);
        assert_eq!(
            VerifiedStream::new(raw, &expected, maximum)
                .err()
                .unwrap()
                .to_string(),
            RECEIPT
        );
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }
}
