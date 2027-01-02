use super::support::*;
use serde_json::json;
use ubeeq_youtube::*;

fn metadata() -> Metadata {
    Metadata {
        title: "Test".into(),
        description: String::new(),
        category_id: "22".into(),
        tags: vec![],
        privacy: Privacy::Private,
        made_for_kids: false,
        contains_synthetic_media: Some(true),
        notify_subscribers: false,
    }
}

#[tokio::test]
async fn recovery_checks_the_selected_video_and_host_time_window_before_processing_finishes() {
    let at = "2026-08-09T10:00:00Z";
    let row = json!({"id":"chosen","snippet":{"channelId":"channel","title":"Test",
        "description":"","publishedAt":at},"processingDetails":{"processingStatus":"processing"},
        "status":{"uploadStatus":"uploaded","privacyStatus":"private",
            "selfDeclaredMadeForKids":false,"containsSyntheticMedia":true}});
    for (path, value, expected) in [
        ("/snippet/title", json!("Test"), true),
        ("/snippet/channelId", json!("another"), false),
        ("/snippet/title", json!("Same Work"), false),
        ("/snippet/description", json!("Different text"), false),
        ("/snippet/description", json!(null), false),
        ("/snippet/publishedAt", json!(null), false),
        ("/snippet/publishedAt", json!("  "), false),
        ("/snippet/publishedAt", json!("2025-08-09T10:00:00Z"), false),
        ("/status/privacyStatus", json!("public"), false),
        ("/status/selfDeclaredMadeForKids", json!(true), false),
        ("/status/containsSyntheticMedia", json!(false), false),
        ("/status/uploadStatus", json!("deleted"), false),
        (
            "/processingDetails/processingStatus",
            json!("failed"),
            false,
        ),
        (
            "/processingDetails/processingStatus",
            json!("succeeded"),
            true,
        ),
    ] {
        let mut video = row.clone();
        *video.pointer_mut(path).unwrap() = value;
        let fake = Mock::new(vec![
            json!({"status":200,"body":{"items":[{"id":"unrelated"},video]}}),
        ]);
        let remote = Client::with_transport(&fake)
            .video(TOKEN, "chosen")
            .await
            .unwrap();
        assert_eq!(
            remote.matches_recovery("channel", &metadata(), |stamp| stamp == at),
            expected,
            "{path}"
        );
        assert!(!remote.matches_recovery("channel", &metadata(), |_| false));
        if path == "/status/privacyStatus" {
            assert_eq!(remote.verify("channel", &metadata()), Verification::Pending);
        }
        assert_eq!(fake.trace().len(), 1);
    }
}

#[tokio::test]
async fn a_receipt_must_match_the_grant_visibility_and_explicit_declarations() {
    let row = json!({"id":"abc", "snippet":{"channelId":"channel"}, "processingDetails":{"processingStatus":"succeeded"},
    "status":{"privacyStatus":"private","selfDeclaredMadeForKids":false,"containsSyntheticMedia":true,"uploadStatus":"uploaded"}});
    for (path, value, expected) in [
        ("/snippet/channelId", json!("channel"), Verification::Ready),
        (
            "/snippet/channelId",
            json!("other"),
            Verification::ChannelMismatch,
        ),
        (
            "/status/privacyStatus",
            json!("unlisted"),
            Verification::PolicyMismatch,
        ),
        (
            "/status/selfDeclaredMadeForKids",
            json!(true),
            Verification::PolicyMismatch,
        ),
        (
            "/status/containsSyntheticMedia",
            json!(false),
            Verification::PolicyMismatch,
        ),
        (
            "/status/containsSyntheticMedia",
            json!("true"),
            Verification::PolicyMismatch,
        ),
        (
            "/status/uploadStatus",
            json!("rejected"),
            Verification::Failed,
        ),
        (
            "/processingDetails/processingStatus",
            json!("terminated"),
            Verification::Failed,
        ),
        (
            "/processingDetails/processingStatus",
            json!("processing"),
            Verification::Pending,
        ),
    ] {
        let mut video = row.clone();
        *video.pointer_mut(path).unwrap() = value;
        let fake = Mock::new(vec![
            json!({"status":200,"body":{"items":[{"id":"other"},video]}}),
        ]);
        let client = Client::with_transport(&fake);
        let remote = client.video(TOKEN, "abc").await.unwrap();
        assert_eq!(remote.verify("channel", &metadata()), expected);
        assert_eq!(fake.trace().len(), 1);
    }
    for items in [json!([]), json!([{"id":"other"}]), json!([row, row])] {
        let fake = Mock::new(vec![json!({"status":200,"body":{"items":items}})]);
        assert!(
            Client::with_transport(&fake)
                .video(TOKEN, "abc")
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn provider_failure_codes_survive_without_private_descriptions() {
    for (status, code) in [
        (401, Code::Authentication),
        (404, Code::SessionExpired),
        (410, Code::SessionExpired),
        (429, Code::RateLimit),
        (403, Code::Rejected),
        (503, Code::Transient),
    ] {
        let fake = Mock::new(vec![
            json!({"status":status,"headers":{"retry-after":"90"},"body":{"error":"sensitive"}}),
        ]);
        let error = Client::with_transport(&fake)
            .query(TOKEN, &Session::parse(SESSION).unwrap(), 20)
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.status, Some(status));
        assert_eq!(error.retry_after_seconds, Some(90));
        for value in ["sensitive", SESSION, TOKEN] {
            assert!(!format!("{error:?} {error}").contains(value));
        }
    }
}
