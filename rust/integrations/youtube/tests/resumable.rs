#[path = "support/readback.rs"]
mod readback;
mod support;
use serde_json::{Value, json};
use support::*;
use ubeeq_youtube::*;

fn initial() -> Value {
    json!({"title":"Original","description":"","tags":["a","two words"],"categoryId":"22","privacy":"private","madeForKids":false,"notifySubscribers":false,"containsSyntheticMedia":true})
}
fn metadata() -> Metadata {
    serde_json::from_value(initial()).unwrap()
}
fn session() -> Session {
    Session::parse(SESSION).unwrap()
}
fn complete() -> Value {
    json!({"status":201,"body":{"id":"done_1"}})
}
fn accepted(end: u64) -> Value {
    json!({"status":308,"headers":{"range":format!("bytes=0-{end}")}})
}
fn probe() -> Value {
    json!({"status":308})
}

#[test]
fn session_urls_are_restricted_and_redacted() {
    assert!(
        Session::parse("https://youtube.googleapis.com/upload/youtube/v3/videos?x=2&upload_id=x")
            .is_ok()
    );
    assert_eq!(session().expose_for_storage(), SESSION);
    assert!(!format!("{:?}", session()).contains("fixture"));
    for url in [
        SESSION.replace("https", "http"),
        SESSION.replace("www.", "www.evil."),
        SESSION.replace("www.", "user@www."),
        SESSION.replace("www.", "@www."),
        SESSION.replace("www.", "www.\\server/"),
        SESSION.replace(".com/", ".com:8080/"),
        SESSION.replace("upload/", "upload/../upload/"),
        SESSION.replace("videos", "channels"),
        SESSION.replace("=fixture", "="),
        SESSION.replace("fixture", "%0A"),
        format!("{SESSION}&upload_id=b"),
        format!("{SESSION}&upload%5fid=b"),
        format!("{SESSION}#"),
        format!(" {SESSION}"),
        format!("{SESSION}\n"),
    ] {
        assert_eq!(
            Session::parse(&url).unwrap_err().code,
            Code::InvalidResponse
        );
    }
}

#[tokio::test]
async fn missing_and_invalid_declarations_fail_before_any_request() {
    let fake = Mock::new(vec![]);
    let client = Client::with_transport(&fake);
    for field in [
        "privacy",
        "madeForKids",
        "notifySubscribers",
        "categoryId",
        "title",
        "description",
        "tags",
    ] {
        let mut m = initial();
        m.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<Metadata>(m).is_err());
    }
    for bad in [Value::Null, json!(1), json!("false")] {
        let mut m = initial();
        m["containsSyntheticMedia"] = bad;
        assert!(serde_json::from_value::<Metadata>(m).is_err());
    }
    for (key, value) in [
        ("description", json!("x".repeat(5001))),
        ("title", json!("🌊".repeat(51))),
        ("title", json!("\u{feff}")),
        ("categoryId", json!("3.4")),
        ("tags", json!([" "])),
        ("tags", json!(["a b", "x".repeat(495)])),
        ("tags", json!(vec!["x"; 101])),
    ] {
        let mut m = initial();
        m[key] = value;
        let input: Metadata = serde_json::from_value(m).unwrap();
        assert_eq!(
            client
                .initiate(TOKEN, 123, "video/mp4", &input)
                .await
                .unwrap_err()
                .code,
            Code::InvalidInput
        );
    }
    for (size, mime, token) in [
        (0, "video/mp4", TOKEN),
        (u64::MAX, "video/mp4", TOKEN),
        (1, "text/plain", TOKEN),
        (1, "video/mp4\r\nHeader: 1", TOKEN),
        (1, "video/webm", "a\nb"),
    ] {
        assert_eq!(
            client
                .initiate(token, size, mime, &metadata())
                .await
                .unwrap_err()
                .code,
            Code::InvalidInput
        );
    }
    assert!(fake.trace().is_empty());
}

#[tokio::test]
async fn lost_initiation_or_untrusted_location_never_retries() {
    for event in [
        Value::Null,
        json!({"status":500}),
        json!({"status":200}),
        json!({"status":307}),
        json!({"status":308,"headers":{"location":SESSION}}),
        json!({"status":201,"headers":{"location":[SESSION,SESSION]}}),
        json!({"status":201,"headers":{"location":"https://example.org/secret"}}),
    ] {
        let fake = Mock::new(vec![event]);
        let err = Client::with_transport(&fake)
            .initiate(TOKEN, 90, "video/webm", &metadata())
            .await
            .unwrap_err();
        assert_eq!(err.code, Code::AmbiguousInitiation);
        assert!(!format!("{err:?}").contains("secret"));
        assert_eq!(fake.trace().len(), 1);
    }
}

#[tokio::test]
async fn the_server_offset_drives_every_read_and_a_second_turn_probes_first() {
    let unit = CHUNK_UNIT as u64;
    let fake = Mock::new(vec![
        probe(),
        accepted(unit - 1),
        accepted(unit - 1),
        complete(),
    ]);
    let client = Client::with_transport(&fake);
    let mut io = Local::default();
    let status = client
        .transfer(
            TOKEN,
            &session(),
            3 * unit,
            &mut io,
            Budget::new(MAX_CHUNK, 1).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status.offset, unit);
    assert!(status.video_id.is_none());
    let status = client
        .transfer(TOKEN, &session(), 3 * unit, &mut io, Budget::default())
        .await
        .unwrap();
    assert_eq!(status.video_id.as_deref(), Some("done_1"));
    assert_eq!(io.reads, [(0, 3 * CHUNK_UNIT), (unit, 2 * CHUNK_UNIT)]);
    assert_eq!(io.checkpoints.len(), 4);
    assert_eq!(
        fake.trace()[2]["headers"]["content-range"],
        format!("bytes */{}", 3 * unit)
    );
}

#[tokio::test]
async fn lost_chunk_or_checkpoint_cannot_trigger_another_write_on_resume() {
    for lost_checkpoint in [false, true] {
        let second = if lost_checkpoint {
            complete()
        } else {
            Value::Null
        };
        let fake = Mock::new(vec![probe(), second, complete()]);
        let client = Client::with_transport(&fake);
        let mut io = Local {
            lose_checkpoint: lost_checkpoint.then_some(2),
            ..Local::default()
        };
        let error = client
            .transfer(TOKEN, &session(), 100, &mut io, Budget::default())
            .await
            .unwrap_err();
        if lost_checkpoint {
            assert!(matches!(error, TransferError::Host(_)));
            assert!(!format!("{error:?}").contains("simulated"));
        } else {
            assert!(matches!(
                error,
                TransferError::Provider(Error {
                    code: Code::Transient,
                    ..
                })
            ));
        }
        io.lose_checkpoint = None;
        let complete = client
            .transfer(TOKEN, &session(), 100, &mut io, Budget::default())
            .await
            .unwrap();
        assert!(complete.video_id.is_some());
        assert_eq!(io.reads, [(0, 100)]);
        assert_eq!(fake.trace().iter().filter(|r| r["data"] != 0).count(), 1);
    }
}

#[tokio::test]
async fn cancellation_after_read_and_short_source_cannot_send_bytes() {
    for (refuse, truncate) in [
        (Some(1), false),
        (Some(2), false),
        (Some(3), false),
        (None, true),
    ] {
        let fake = Mock::new(vec![probe()]);
        let client = Client::with_transport(&fake);
        let mut io = Local {
            refuse,
            truncate,
            ..Local::default()
        };
        assert!(
            client
                .transfer(TOKEN, &session(), 15, &mut io, Budget::default())
                .await
                .is_err()
        );
        assert!(fake.trace().iter().all(|r| r["data"] == 0));
        if refuse == Some(3) {
            assert_eq!(io.reads, [(0, 15)]);
        }
    }
}

#[tokio::test]
async fn malformed_forward_and_backwards_acknowledgements_do_not_advance_checkpoints() {
    let unit = CHUNK_UNIT as u64;
    for (response, code) in [
        (accepted(1), Code::InvalidResponse),
        (accepted(unit - 1), Code::Transient),
        (accepted(unit * 2), Code::InvalidResponse),
        (accepted(unit * 3), Code::InvalidResponse),
        (
            json!({"status":308,"headers":{"range":["bytes=0-0","bytes=0-1"]}}),
            Code::InvalidResponse,
        ),
        (
            json!({"status":308,"headers":{"range":"bytes=1-5"}}),
            Code::InvalidResponse,
        ),
        (
            json!({"status":200,"body":{"id":"bad/id"}}),
            Code::InvalidResponse,
        ),
        (
            json!({"status":200,"body":" ".repeat(MAX_RESPONSE+1)}),
            Code::InvalidResponse,
        ),
    ] {
        let fake = Mock::new(vec![accepted(unit - 1), response]);
        let client = Client::with_transport(&fake);
        let mut io = Local::default();
        let err = client
            .transfer(
                TOKEN,
                &session(),
                unit * 3,
                &mut io,
                Budget::new(CHUNK_UNIT, 1).unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err,TransferError::Provider(Error{code:value,..}) if value==code));
        assert_eq!(io.checkpoints.len(), 1);
    }
}

#[tokio::test]
async fn range_and_budget_validation_are_local() {
    let fake = Mock::new(vec![]);
    let client = Client::with_transport(&fake);
    for (unit, n) in [
        (0, 1),
        (CHUNK_UNIT + 1, 2),
        (MAX_CHUNK + 1, 1),
        (CHUNK_UNIT, 0),
        (MAX_CHUNK, 9),
    ] {
        assert!(Budget::new(unit, n).is_err());
    }
    for (size, offset, len) in [
        (0, 0, 1),
        (5, 0, 2),
        (4, 1, 4),
        (1, u64::MAX, 2),
        (1, 0, 0),
        (10_000_000, 0, MAX_CHUNK + 1),
    ] {
        assert_eq!(
            client
                .upload_chunk(TOKEN, &session(), size, offset, vec![0; len])
                .await
                .unwrap_err()
                .code,
            Code::InvalidInput
        );
    }
    assert!(client.video(TOKEN, "id&extra=1").await.is_err());
    assert!(fake.trace().is_empty());
}
