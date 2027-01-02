use serde_json::{Value, json};
use ubeeq_publication_preflight::discord::{Journal, ReviewRequired, Target};
const MSG: &str = "400000000000000010";
const OTHER: &str = "400000000000000011";
const ROOM: &str = "400000000000000012";
const GUILD: &str = "400000000000000013";
fn failed() -> Value {
    json!({"status":"failed","errorCode":"PUBLICATION_BLOCKED","remoteMessageId":MSG,"attemptCount":2,
        "discordPublication":{"layout":"channel","guildId":GUILD,"batches":[
         {"status":"sent","messageId":MSG,"remoteSnapshot":{"id":MSG,"channelId":ROOM},"attempts":1},
         {"status":"queued","attempts":1},{"status":"queued"}]}})
}
fn journal(v: &Value) -> Journal {
    serde_json::from_value(v.clone()).unwrap()
}
fn target() -> Option<Target<'static>> {
    Some(Target {
        channel_id: ROOM,
        guild_id: Some(GUILD),
    })
}
fn blocked(v: &Value) {
    assert_eq!(journal(v).remaining(target()), Err(ReviewRequired))
}
#[test]
fn retain_only_confirmed_prefix() {
    let mut v = failed();
    assert_eq!(journal(&v).remaining(target()), Ok(1..3));
    v["status"] = json!("retry_scheduled");
    v["errorCode"] = json!("RATE_LIMITED");
    assert_eq!(journal(&v).remaining(target()), Ok(1..3));
    v["discordPublication"]["batches"][1]["attempts"] = json!(0);
    blocked(&v);
    v["status"] = json!("queued");
    v["errorCode"] = Value::Null;
    assert_eq!(journal(&v).remaining(target()), Ok(1..3));
    v["discordPublication"]["batches"] = json!([{"status":"queued"}]);
    v["attemptCount"] = json!(0);
    blocked(&v);
    v["remoteMessageId"] = Value::Null;
    assert_eq!(journal(&v).remaining(target()), Ok(0..1));
}
#[test]
fn require_reconciliation_when_evidence_is_ambiguous() {
    for patch in [
        json!({"status":"sending"}),
        json!({"messageId":OTHER}),
        json!({"remoteSnapshot":{"id":OTHER}}),
        json!({"attempts":u64::MAX}),
    ] {
        let mut v = failed();
        v["discordPublication"]["batches"][1]
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        blocked(&v);
    }
    for patch in [
        json!({"errorCode":"DELIVERY_UNCERTAIN"}),
        json!({"errorCode":null}),
        json!({"attemptCount":1}),
        json!({"remoteMessageId":OTHER}),
        json!({"status":"sending"}),
        json!({"sentAt":"now"}),
        json!({"status":"sent"}),
    ] {
        let mut v = failed();
        v.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        blocked(&v);
    }
}
#[test]
fn receipts_cannot_repeat_skip_or_move() {
    let mut v = failed();
    let sent = v["discordPublication"]["batches"][0].clone();
    let pending = v["discordPublication"]["batches"][2].clone();
    v["discordPublication"]["batches"] = json!([sent, sent, pending]);
    blocked(&v);
    v["discordPublication"]["batches"] = json!([sent, pending, sent]);
    blocked(&v);
    v["discordPublication"]["batches"] = json!([sent]);
    blocked(&v);
    for (name, value) in [
        ("attempts", json!(0)),
        ("messageId", json!("broken")),
        ("remoteSnapshot", json!({"id":OTHER})),
        ("remoteSnapshot", json!({"id":MSG,"channelId":OTHER})),
    ] {
        let mut v = failed();
        v["discordPublication"]["batches"][0][name] = value;
        blocked(&v);
    }
    let mut v = failed();
    v["discordPublication"]["guildId"] = json!(OTHER);
    blocked(&v);
}
#[test]
fn distinguish_thread_receipt_from_first_message() {
    let mut v = failed();
    let post = &mut v["discordPublication"];
    post["layout"] = json!("new_thread");
    post["threadId"] = json!(OTHER);
    post["batches"][0]["remoteSnapshot"]["channelId"] = json!(OTHER);
    blocked(&v);
    v["remoteMessageId"] = json!(OTHER);
    assert_eq!(journal(&v).remaining(target()), Ok(1..3));
    v["discordPublication"]["batches"] = json!([{"status":"queued","attempts":1}]);
    v["remoteMessageId"] = Value::Null;
    assert_eq!(journal(&v).remaining(target()), Ok(0..1));
    v["discordPublication"]["layout"] = json!("channel");
    blocked(&v);
    v["discordPublication"]["layout"] = json!("existing_thread");
    v["discordPublication"]["threadId"] = Value::Null;
    blocked(&v);
}
#[test]
fn malformed_and_oversized_progress_is_rejected() {
    for n in [0, 201] {
        let mut v = failed();
        v["discordPublication"]["batches"] = json!(vec![json!({"status":"queued"}); n]);
        v["remoteMessageId"] = Value::Null;
        blocked(&v);
    }
    let mut v = failed();
    v["discordPublication"]["batches"][1]["remoteSnapshot"] = json!({});
    assert!(serde_json::from_value::<Journal>(v).is_err());
}
