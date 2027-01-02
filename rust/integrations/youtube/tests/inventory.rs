use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};
use ubeeq_youtube::{
    Client, Code, MAX_RESPONSE, Privacy, Reply, Request, Transport, TransportError,
};

struct Fixture {
    replies: Mutex<VecDeque<Result<Reply, TransportError>>>,
    urls: Mutex<Vec<reqwest::Url>>,
}
fn reply(status: u16, body: Value) -> Result<Reply, TransportError> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("retry-after", "91".parse().unwrap());
    Ok(Reply {
        status,
        headers,
        body: body.to_string().into_bytes(),
    })
}
impl Fixture {
    fn new(values: Vec<Value>) -> Self {
        Self {
            replies: Mutex::new(values.into_iter().map(|v| reply(200, v)).collect()),
            urls: Mutex::default(),
        }
    }
}
impl Transport for &Fixture {
    async fn send(&self, req: Request) -> Result<Reply, TransportError> {
        let r = req.as_http();
        assert_eq!(r.method(), "GET");
        assert!(r.body().is_none());
        assert_eq!(
            r.url().origin().ascii_serialization(),
            "https://www.googleapis.com"
        );
        assert!(!r.url().as_str().contains("synthetic-token"));
        assert!(r.headers()["authorization"].is_sensitive());
        self.urls.lock().unwrap().push(r.url().clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request")
    }
}
const TOKEN: &str = "synthetic-token";
fn channel() -> Value {
    json!({"items":[{"id":"channel","snippet":{"title":"Test","publishedAt":"2022-09-01T00:00:00Z","description":"Profile","thumbnails":{"high":{"url":"https://example.org/ignore"},"medium":{"url":"https://yt3.ggpht.com/public"}}},"statistics":{"viewCount":"47","videoCount":"3"},"contentDetails":{"relatedPlaylists":{"uploads":"list1"}}}]})
}
fn entries(ids: &[&str]) -> Value {
    json!({"items":ids.iter().map(|id|json!({"contentDetails":{"videoId":id}})).collect::<Vec<_>>()})
}
fn video(id: &str, state: &str) -> Value {
    json!({"id":id,"snippet":{"channelId":"channel","title":"Title","description":"Caption","tags":["one","two"],"thumbnails":{"high":{"url":"https://i.ytimg.com/vi/id/hqdefault.jpg"}}},"contentDetails":{"duration":"PT2M"},"statistics":{"viewCount":"0","likeCount":"12"},"status":{"privacyStatus":state},"unexpected":"hidden"})
}
#[tokio::test]
async fn channel_and_ordered_page_match_only_the_authorized_uploads() {
    let mut page = entries(&["a", "b", "c"]);
    page["nextPageToken"] = json!("next");
    let f = Fixture::new(vec![
        channel(),
        page,
        json!({"items":[video("c","public"),video("b","private"),video("a","unlisted")]}),
        entries(&[]),
    ]);
    let client = Client::with_transport(&f);
    let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
    assert_eq!(ch.id(), "channel");
    assert_eq!(ch.playlist_id(), "list1");
    assert_eq!(ch.title, "Test");
    assert_eq!(ch.view_count, Some(47));
    assert_eq!(ch.video_count, Some(3));
    assert_eq!(
        ch.thumbnail_url.as_deref(),
        Some("https://yt3.ggpht.com/public")
    );
    let response = client
        .upload_page(TOKEN, &ch, Some("before+&key=1"), 3)
        .await
        .unwrap();
    let videos = &response.videos;
    assert_eq!(
        videos
            .iter()
            .map(|v| (v.id.as_str(), v.privacy))
            .collect::<Vec<_>>(),
        [
            ("a", Privacy::Unlisted),
            ("b", Privacy::Private),
            ("c", Privacy::Public)
        ]
    );
    assert_eq!(videos[0].duration.as_deref(), Some("PT2M"));
    assert_eq!(videos[0].view_count, Some(0));
    assert_eq!(videos[0].like_count, Some(12));
    assert_eq!(videos[0].comment_count, None);
    assert!(!serde_json::to_string(videos).unwrap().contains("hidden"));
    assert_eq!(response.next_page_token.as_deref(), Some("next"));
    let empty = client
        .upload_page(TOKEN, &ch, response.next_page_token.as_deref(), 50)
        .await
        .unwrap();
    assert!(empty.videos.is_empty() && empty.next_page_token.is_none());
    let urls = f.urls.lock().unwrap();
    let query = |i: usize, k: &str| {
        urls[i]
            .query_pairs()
            .find(|(key, _)| key == k)
            .unwrap()
            .1
            .into_owned()
    };
    assert_eq!(
        urls.iter().map(|u| u.path()).collect::<Vec<_>>(),
        [
            "/youtube/v3/channels",
            "/youtube/v3/playlistItems",
            "/youtube/v3/videos",
            "/youtube/v3/playlistItems"
        ]
    );
    assert_eq!(query(0, "mine"), "true");
    assert_eq!(query(1, "pageToken"), "before+&key=1");
    assert_eq!(query(1, "playlistId"), "list1");
    assert_eq!(query(1, "maxResults"), "3");
    assert!(!urls[1].query_pairs().any(|(key, _)| key == "key"));
    assert_eq!(query(2, "id"), "a,b,c");
    assert_eq!(query(3, "pageToken"), "next");
}
#[tokio::test]
async fn missing_ambiguous_or_changed_identity_stops_before_listing() {
    for mut item in [
        json!({"items":[]}),
        json!({"items":[channel()["items"][0],channel()["items"][0]]}),
        json!({"items":channel()["items"],"nextPageToken":"more"}),
        json!({"items":[{"id":"channel","snippet":{}}]}),
        channel(),
    ] {
        if item == channel() {
            item["items"][0]["id"] = json!("another");
        }
        let f = Fixture::new(vec![item]);
        let client = Client::with_transport(&f);
        assert_eq!(
            client
                .inventory_channel(TOKEN, "channel")
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidResponse
        );
    }
}
#[tokio::test]
async fn invalid_inputs_never_reach_transport() {
    let f = Fixture::new(vec![channel()]);
    let client = Client::with_transport(&f);
    assert!(client.inventory_channel(TOKEN, "a&b").await.is_err());
    let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
    for (limit, cursor) in [(0, None), (51, None), (10, Some("")), (10, Some("x\r\ny"))] {
        assert_eq!(
            client
                .upload_page(TOKEN, &ch, cursor, limit)
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidInput
        );
    }
}
#[tokio::test]
async fn duplicate_or_malformed_playlist_cannot_advance_cursor() {
    for page in [
        json!({}),
        json!({"items":[{}]}),
        entries(&["a", "a"]),
        entries(&["a", "b", "c"]),
        entries(&["a,b"]),
        json!({"items":[],"nextPageToken":"next"}),
        json!({"items":entries(&["a"])["items"],"nextPageToken":"same"}),
        json!({"items":[],"error":{"code":"hidden"}}),
    ] {
        let f = Fixture::new(vec![channel(), page]);
        let client = Client::with_transport(&f);
        let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
        assert_eq!(
            client
                .upload_page(TOKEN, &ch, Some("same"), 2)
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidResponse
        );
    }
}
#[tokio::test]
async fn reject_partial_duplicate_wrong_channel_or_unknown_privacy() {
    let good = video("a", "private");
    let mut other = video("b", "public");
    other["snippet"]["channelId"] = json!("foreign");
    let mut stats = video("b", "private");
    stats["statistics"]["viewCount"] = json!("-23");
    for (details, why) in [
        (json!([good]), Code::Transient),
        (json!([good, good]), Code::InvalidResponse),
        (json!([good, video("c", "private")]), Code::InvalidResponse),
        (json!([good, other]), Code::InvalidResponse),
        (json!([good, video("b", "unknown")]), Code::InvalidResponse),
        (json!([good, stats]), Code::InvalidResponse),
    ] {
        let f = Fixture::new(vec![
            channel(),
            entries(&["a", "b"]),
            json!({"items":details}),
        ]);
        let client = Client::with_transport(&f);
        let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
        assert_eq!(
            client
                .upload_page(TOKEN, &ch, None, 10)
                .await
                .err()
                .unwrap()
                .code,
            why
        );
    }
}
#[tokio::test]
async fn failed_reads_stay_redacted_and_never_look_like_empty_pages() {
    for (result, why) in [
        (
            reply(400, json!({"reason":"invalidPageToken"})),
            Code::Rejected,
        ),
        (reply(401, json!("private-body")), Code::Authentication),
        (
            reply(
                403,
                json!({"error":{"errors":[{"reason":"quotaExceeded"}]}}),
            ),
            Code::RateLimit,
        ),
        (reply(403, json!("private-body")), Code::Rejected),
        (reply(429, json!("private-body")), Code::RateLimit),
        (reply(503, json!("private-body")), Code::Transient),
        (reply(302, json!("private-body")), Code::Rejected),
        (
            reply(200, json!({"items":[],"ignored":"x".repeat(MAX_RESPONSE)})),
            Code::InvalidResponse,
        ),
        (Err(TransportError::Unavailable), Code::Transient),
    ] {
        let f = Fixture::new(vec![channel()]);
        f.replies.lock().unwrap().push_back(result);
        let client = Client::with_transport(&f);
        let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
        let err = client.upload_page(TOKEN, &ch, None, 1).await.err().unwrap();
        assert_eq!(err.code, why);
        if why == Code::RateLimit {
            assert_eq!(err.retry_after_seconds, Some(91));
        }
        assert!(!format!("{err:?}").contains("private-body"));
    }
}

fn playlist(owner: &str) -> Value {
    json!({
        "id":"private1",
        "snippet":{"channelId":owner,"title":"Watch later"},
        "contentDetails":{"itemCount":3},
        "status":{"privacyStatus":"private"}
    })
}
#[tokio::test]
async fn memberships_keep_order_but_never_import_or_claim_another_channels_work() {
    let mut changed = channel();
    changed["items"][0]["id"] = json!("other");
    let f = Fixture::new(vec![
        channel(),
        json!({"items":[playlist("channel")],"nextPageToken":"again"}),
        entries(&["a", "outside", "a"]),
        changed,
    ]);
    let client = Client::with_transport(&f);
    let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
    let page = client.playlist_page(TOKEN, &ch, None, 10).await.unwrap();
    assert_eq!(page.next_page_token.as_deref(), Some("again"));
    let list = &page.playlists[0];
    assert_eq!(list.id(), "private1");
    assert_eq!(list.channel_id(), "channel");
    assert_eq!(list.privacy, Privacy::Private);
    assert_eq!(list.item_count, 3);
    let members = client
        .playlist_members(TOKEN, &ch, list, None, 10)
        .await
        .unwrap();
    assert_eq!(members.video_ids, ["a", "outside", "a"]);
    let other = client.inventory_channel(TOKEN, "other").await.unwrap();
    assert!(
        client
            .playlist_members(TOKEN, &other, list, None, 10)
            .await
            .is_err()
    );
    let urls = f.urls.lock().unwrap();
    assert_eq!(urls.len(), 4);
    assert_eq!(urls[1].path(), "/youtube/v3/playlists");
    assert!(
        urls[1]
            .query_pairs()
            .any(|(k, v)| k == "mine" && v == "true")
    );
    assert!(
        urls[2]
            .query_pairs()
            .any(|(k, v)| k == "playlistId" && v == "private1")
    );
}
#[tokio::test]
async fn wrong_owner_and_duplicate_lists_fail_before_membership_reads() {
    for items in [
        json!([playlist("other")]),
        json!([playlist("channel"), playlist("channel")]),
    ] {
        let f = Fixture::new(vec![channel(), json!({"items":items})]);
        let client = Client::with_transport(&f);
        let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
        assert_eq!(
            client
                .playlist_page(TOKEN, &ch, None, 10)
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidResponse
        );
    }
}

fn thread() -> Value {
    json!({"id":"thread-id","snippet":{
        "videoId":"v","channelId":"channel","totalReplyCount":4,
        "topLevelComment":{"id":"top","snippet":{
            "videoId":"v","channelId":"channel","textDisplay":"<hello>",
            "authorDisplayName":"User","authorProfileImageUrl":"https://example.org/x",
            "publishedAt":"2026-04-14T00:00:00Z","other":"private"
        }}
    }})
}
#[tokio::test]
async fn comments_preserve_text_paging_and_counts_without_returning_raw_payloads() {
    let f = Fixture::new(vec![
        channel(),
        json!({"items":[thread()],"nextPageToken":"more"}),
    ]);
    let client = Client::with_transport(&f);
    let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
    let page = client
        .comment_page(TOKEN, &ch, "v", Some("after"), 12)
        .await
        .unwrap();
    let c = &page.comments[0];
    assert_eq!(c.id, "top");
    assert_eq!(c.thread_id.as_deref(), Some("thread-id"));
    assert_eq!(c.text, "<hello>");
    assert_eq!(c.reply_count, 4);
    assert_eq!(c.author_name.as_deref(), Some("User"));
    assert_eq!(c.avatar_url, None);
    assert!(!serde_json::to_string(c).unwrap().contains("private"));
    assert_eq!(page.next_page_token.as_deref(), Some("more"));
    let urls = f.urls.lock().unwrap();
    assert_eq!(urls[1].path(), "/youtube/v3/commentThreads");
    for (key, value) in [
        ("videoId", "v"),
        ("textFormat", "plainText"),
        ("pageToken", "after"),
    ] {
        assert!(urls[1].query_pairs().any(|(k, v)| k == key && v == value));
    }
}
#[tokio::test]
async fn a_mismatched_nested_identity_or_duplicate_comment_invalidates_the_page() {
    let mut invalid_id = thread();
    invalid_id["id"] = json!("a/b");
    let mut other = thread();
    other["snippet"]["topLevelComment"]["snippet"]["videoId"] = json!("other");
    let mut changed = thread();
    changed["snippet"]["channelId"] = json!("elsewhere");
    for items in [
        json!([other]),
        json!([changed]),
        json!([thread(), thread()]),
        json!([invalid_id]),
    ] {
        let f = Fixture::new(vec![channel(), json!({"items":items})]);
        let client = Client::with_transport(&f);
        let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
        assert_eq!(
            client
                .comment_page(TOKEN, &ch, "v", None, 5)
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidResponse
        );
    }
}
#[tokio::test]
async fn refresh_only_accepts_known_bounded_video_identifiers() {
    let f = Fixture::new(vec![
        channel(),
        json!({"items":[video("known","unlisted")]}),
    ]);
    let client = Client::with_transport(&f);
    let ch = client.inventory_channel(TOKEN, "channel").await.unwrap();
    for ids in [
        vec!["one".into(), "one".into()],
        vec!["bad,id".into()],
        (0..51).map(|v| v.to_string()).collect(),
    ] {
        assert_eq!(
            client
                .inventory_details(TOKEN, &ch, &ids)
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidInput
        );
    }
    let known = client
        .inventory_details(TOKEN, &ch, &["known".into()])
        .await
        .unwrap();
    assert_eq!(known[0].privacy, Privacy::Unlisted);
}
