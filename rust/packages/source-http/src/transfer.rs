use super::*;

fn content_error(message: &str) -> Error {
    Error::public(409, "upload_content_conflict", message)
}

/// Supply chunks with backpressure. Hold the final chunk until a verified
/// digest and EOF so a failed verification cannot deliver a complete body.
pub struct CheckedBody<'a, B> {
    incoming: &'a mut B,
    remaining: u64,
    sha: Sha256,
    expected: &'a str,
    finished: bool,
}
impl<B: Incoming> CheckedBody<'_, B> {
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if self.finished {
            return Ok(None);
        }
        let mismatch =
            || content_error("Original bytes differ from the prepared size or checksum.");
        let chunk = loop {
            let bytes = self.incoming.next().await?.ok_or_else(mismatch)?;
            if !bytes.is_empty() {
                break bytes;
            }
        };
        self.remaining = self
            .remaining
            .checked_sub(chunk.len() as u64)
            .ok_or_else(|| content_error("Original bytes exceed the prepared size."))?;
        self.sha.update(&chunk);
        if self.remaining == 0 {
            while let Some(extra) = self.incoming.next().await? {
                if !extra.is_empty() {
                    return Err(content_error("Original bytes exceed the prepared size."));
                }
            }
            let mut digest = String::with_capacity(64);
            for byte in self.sha.clone().finalize() {
                use std::fmt::Write;
                write!(digest, "{byte:02x}").unwrap();
            }
            if digest != self.expected {
                return Err(mismatch());
            }
            self.finished = true;
        }
        Ok(Some(chunk))
    }
}

pub(super) async fn upload<F: Files, B: Incoming>(
    ctx: &F,
    actor: Actor<'_>,
    view: View<F::Guard>,
    request: &Request<'_>,
    incoming: &mut B,
    maximum: u64,
    now: impl Fn() -> i64,
) -> Result<Response<F::Stream>> {
    let file = &view.files[0];
    if request.content_type.and_then(|s| s.split(';').next()) != Some("application/octet-stream") {
        return Err(Error::public(
            415,
            "invalid_upload_type",
            "The local original transfer requires application/octet-stream.",
        ));
    }
    let bytes = positive(&file["sizeBytes"])?;
    if bytes > maximum.min(ctx.maximum_bytes()) {
        return Err(Error::public(
            413,
            "direct_upload_required",
            "This original exceeds the configured local transfer allowance.",
        ));
    }
    if request
        .content_length
        .is_some_and(|s| s.trim().parse::<u64>().ok() != Some(bytes))
    {
        return Err(content_error(
            "Original transfer size differs from the prepared upload.",
        ));
    }
    let session = Session::read(
        actor.scope,
        view.journal.as_ref().ok_or_else(|| {
            Error::public(
                404,
                "upload_not_found",
                "This original has no owned upload session.",
            )
        })?,
    )?;
    let error = match session.phase() {
        Phase::Sealed => Some("upload_closed"),
        Phase::Closing => Some("upload_recovery_pending"),
        Phase::Retained => Some("upload_retained"),
        _ => None,
    };
    if let Some(code) = error {
        return Err(Failure::Refused {
            status: 409,
            code: code.into(),
        }
        .into());
    }
    session.verify_file(file)?;
    let v = session.value();
    let deadline = v["expiresAt"]
        .as_str()
        .and_then(|s| ubeeq_ecmascript_date::parse(s, &ubeeq_ecmascript_date::Utc))
        .ok_or(Error::Unavailable)?;
    if session.phase() != Phase::Issued
        || session.file_id() != actor.file_id
        || v["actorId"] != actor.actor_id
        || file["uploadState"] != "pending"
        || !file["cancellation"].is_null()
        || deadline <= now() as f64
    {
        return Err(not_pending(
            "This original has no active upload capability.",
        ));
    }
    let expected = v["object"]["checksum"].as_str().ok_or(Error::Unavailable)?;
    confirm(ctx, view.guard).await?;
    if deadline <= now() as f64 {
        return Err(not_pending(
            "This original has no active upload capability.",
        ));
    }
    let mut body = CheckedBody {
        incoming,
        remaining: bytes,
        sha: Sha256::new(),
        expected,
        finished: false,
    };
    ctx.accept(&session, &mut body).await?;
    if !body.finished {
        return Err(Error::Unavailable);
    }
    Ok(Response::new(204, Body::Empty))
}

fn filename(value: &str) -> String {
    let mut name = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~!".contains(&byte) {
            name.push(byte as char);
        } else {
            use std::fmt::Write;
            write!(name, "%{byte:02X}").unwrap();
        }
    }
    name
}

pub(super) async fn download<F: Files>(
    ctx: &F,
    actor: Actor<'_>,
    view: View<F::Guard>,
    clock: impl Fn() -> i64,
) -> Result<Response<F::Stream>> {
    let file = &view.files[0];
    let session = Session::read(
        actor.scope,
        view.journal.as_ref().ok_or_else(missing_receipt)?,
    )?;
    let receipt = session
        .value()
        .get("completedObject")
        .ok_or_else(missing_receipt)?;
    if session.phase() != Phase::Completed
        || session.file_id() != actor.file_id
        || session.value().get("removal").is_some()
        || file["uploadState"] != "ready"
        || !file["cancellation"].is_null()
        || file["checksumSha256"] != receipt["checksum"]
        || session.verify_file(file).is_err()
    {
        return Err(Error::public(
            409,
            "original_unavailable",
            "The exact completed original is unavailable.",
        ));
    }
    let name = file["originalFilename"].as_str().unwrap_or(actor.file_id);
    let amount = positive(&receipt["byteLength"])?;
    confirm(ctx, view.guard).await?;
    let deadline = clock().checked_add(60_000).ok_or(Error::Unavailable)?;
    match ctx.download(receipt, deadline).await? {
        Delivery::Link { url, expires_at } => {
            let expires = ubeeq_ecmascript_date::parse(&expires_at, &ubeeq_ecmascript_date::Utc)
                .ok_or(Error::Unavailable)?;
            if !secure_url(&url) || expires > deadline as f64 || expires <= clock() as f64 {
                return Err(Error::Unavailable);
            }
            Ok(Response::json(
                200,
                json!({"filename":name,"url":url,"expiresAt":expires_at}),
            ))
        }
        Delivery::Stream(mut stream) => {
            if stream.object()["checksum"] != receipt["checksum"] {
                stream.close();
                return Err(Error::public(
                    409,
                    "original_unavailable",
                    "The exact completed original is unavailable.",
                ));
            }
            let verified = VerifiedStream::new(stream, receipt, amount).map_err(|_| {
                Error::public(
                    409,
                    "original_unavailable",
                    "Original stream version changed.",
                )
            })?;
            let mut response = Response::new(200, Body::Stream(verified));
            response
                .headers
                .insert("content-type".into(), "application/octet-stream".into());
            response
                .headers
                .insert("content-length".into(), amount.to_string());
            response.headers.insert(
                "content-disposition".into(),
                format!("attachment; filename*=UTF-8''{}", filename(name)),
            );
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    struct Input(std::vec::IntoIter<Vec<u8>>);
    impl Incoming for Input {
        async fn next(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(self.0.next())
        }
    }
    fn input(chunks: &[&[u8]]) -> Input {
        Input(
            chunks
                .iter()
                .map(|c| c.to_vec())
                .collect::<Vec<_>>()
                .into_iter(),
        )
    }
    fn checked(incoming: &mut Input) -> CheckedBody<'_, Input> {
        CheckedBody {
            incoming,
            remaining: 3,
            sha: Sha256::new(),
            expected: ABC,
            finished: false,
        }
    }

    #[tokio::test]
    async fn releases_exactly_one_final_chunk_after_eof() {
        let mut stream = input(&[b"", b"a", b"", b"bc", b""]);
        let mut body = checked(&mut stream);
        assert_eq!(body.next().await.unwrap().unwrap(), b"a");
        assert!(!body.finished);
        assert_eq!(body.next().await.unwrap().unwrap(), b"bc");
        assert!(body.finished);
        assert_eq!(body.next().await.unwrap(), None);
        assert_eq!(body.next().await.unwrap(), None);
    }

    #[tokio::test]
    async fn never_releases_a_corrupt_or_oversized_final_chunk() {
        for tail in [
            vec![b"bd".as_slice()],
            vec![b"bcd"],
            vec![b"bc", b"", b"d"],
            vec![],
        ] {
            let mut chunks = vec![b"a".as_slice()];
            chunks.extend(tail);
            let mut stream = input(&chunks);
            let mut body = checked(&mut stream);
            assert_eq!(body.next().await.unwrap().unwrap(), b"a");
            assert!(matches!(
                body.next().await,
                Err(Error::Public { status: 409, .. })
            ));
            assert!(!body.finished);
        }
    }

    #[tokio::test]
    async fn counts_bytes_across_chunks_before_parsing() {
        let bytes = br#"{"sizeBytes":5.0,"expectedRevision":2e0}"#;
        let mut stream = input(&[&bytes[..6], &bytes[6..]]);
        assert!(matches!(
            object(&mut stream, bytes.len() - 1).await,
            Err(Error::Public { status: 413, .. })
        ));
        let mut stream = input(&[bytes]);
        assert_eq!(
            object(&mut stream, bytes.len()).await.unwrap(),
            json!({"sizeBytes":5,"expectedRevision":2})
        );
        let mut stream = input(&[b"[]"]);
        assert!(matches!(
            object(&mut stream, 2).await,
            Err(Error::Public { status: 400, .. })
        ));
    }

    #[test]
    fn decodes_only_one_valid_file_segment() {
        assert_eq!(identity("a%2D9%2e_z").unwrap(), "a-9._z");
        assert!(identity(&"a".repeat(200)).is_ok());
        for invalid in [
            "",
            "_file",
            "..",
            "a%2fb",
            "a%252fb",
            "a%5cb",
            "a%",
            "a%2",
            "a%GG",
            "a%00",
            &"a".repeat(201),
        ] {
            assert!(identity(invalid).is_err());
        }
    }

    #[test]
    fn forbids_credentials_or_fragments_in_delivery_capabilities() {
        assert!(secure_url("https://objects.invalid/key?signature=testing"));
        for url in [
            "http://objects.invalid/key",
            "https://user@objects.invalid/key",
            "https://objects.invalid/#frag",
            "https://objects.invalid/\nkey",
            "file:///key",
            "//objects.invalid/key",
        ] {
            assert!(!secure_url(url));
        }
    }
}
