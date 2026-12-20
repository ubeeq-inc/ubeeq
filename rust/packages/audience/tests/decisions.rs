use serde_json::{Value, json};
use ubeeq_audience::{Error, email, mailing::*, photography::*};
const NOW: i64 = 1_800_000_000_000;
const ORIGIN: &str = "https://app.example.test/nested/?ignored=1";
const CREATOR: &str = "writer + one";
const EMAIL: &str = "reader@example.test";

fn status<T>(result: Result<T, Error>, expected: u16) {
    match result {
        Err(error) => assert_eq!(error.status, expected),
        Ok(_) => panic!("expected a rejection"),
    }
}

fn list() -> Profile {
    Profile {
        enabled: true,
        offers: vec![Offer {
            id: "prints".into(),
            title: "Prints".into(),
            description: "".into(),
            enabled: true,
            asset_ids: vec!["one".into()],
            asset_work_ids: [("one".into(), "work".into())].into(),
        }],
        ..Profile::default()
    }
}
fn signup(list: &Profile, now: i64) -> Signup<'_> {
    Signup::new(
        list,
        &json!({"email":" Reader@Example.TEST ","consent":true,"offerId":"prints"}),
        "192.0.2.1",
        now,
    )
    .unwrap()
}

fn start(list: &Profile, now: i64) -> (Subscriber, String) {
    let request = signup(list, now);
    let change = request.subscribe(CREATOR, ORIGIN, None).unwrap();
    let notice = change.notice.unwrap();
    let url = notice.message.lines().nth(2).unwrap();
    assert!(url.starts_with("https://app.example.test/mailing/writer%20%2B%20one/confirm/"));
    let secret = url.split_once('#').unwrap().1;
    assert_eq!(secret.len(), 43);
    assert!(
        !serde_json::to_string(&change.record)
            .unwrap()
            .contains(secret)
    );
    assert!(!change.reply.to_string().contains(secret));
    (change.record, secret.into())
}

#[test]
fn enrollment_counts_ip_reservations_separately_from_per_email_limits() {
    let p = list();
    let request = signup(&p, NOW);
    let mut rate = None;
    for i in 0..20 {
        let change = request.reserve(rate).unwrap();
        assert_eq!(change.expected_revision, i);
        rate = Some(change.record);
    }
    let last = rate.unwrap();
    let mut wrong = last.clone();
    wrong.id = "other".into();
    status(request.reserve(Some(wrong)), 503);
    status(request.reserve(Some(last)), 429);
    let (s, _) = start(&p, NOW);
    status(
        signup(&p, NOW + 59_999).subscribe(CREATOR, ORIGIN, Some(s.clone())),
        429,
    );
    let mut row = s;
    for i in 1..5 {
        row = signup(&p, NOW + i * 60_000)
            .subscribe(CREATOR, ORIGIN, Some(row))
            .unwrap()
            .record;
    }
    status(
        signup(&p, NOW + 300_000).subscribe(CREATOR, ORIGIN, Some(row.clone())),
        429,
    );
    let final_row = signup(&p, NOW + 3_600_000)
        .subscribe(CREATOR, ORIGIN, Some(row))
        .unwrap()
        .record;
    assert_eq!(final_row.request_times.len(), 5);
    assert!(!final_row.request_times.contains(&NOW));
}

#[test]
fn confirm_once_and_recheck_access_at_download() {
    let mut p = list();
    let (row, secret) = start(&p, NOW);
    let id = row.id.clone();
    let run = |s, t| confirm(&p, CREATOR, ORIGIN, &id, s, Some(row.clone()), t);
    status(run("other", NOW), 401);
    status(run(&secret, NOW + 86_400_000), 401);
    let first = run(&secret, NOW + 1).unwrap();
    let second = run(&secret, NOW + 2).unwrap();
    // Both proposals guard the same revision. The host can commit only one.
    assert_eq!(
        first.subscriber.expected_revision,
        second.subscriber.expected_revision
    );
    assert_eq!(first.subscriber.record.revision, row.revision + 2);
    assert_eq!(first.reply(true)["notification"], "sent");
    assert_eq!(first.reply(false)["notification"], "failed");
    let active = first.subscriber.record;
    status(
        confirm(
            &p,
            CREATOR,
            ORIGIN,
            &id,
            &secret,
            Some(active.clone()),
            NOW + 2,
        ),
        401,
    );
    let grant = first.grant.unwrap();
    let token = first.subscriber.reply["token"].as_str().unwrap();
    assert!(!serde_json::to_string(&grant).unwrap().contains(token));
    assert!(
        verify_download(
            Download::Mailing,
            &p,
            &grant.id,
            Some(&grant),
            token,
            grant.expires_at - 1
        )
        .is_ok()
    );
    status(
        verify_download(
            Download::Mailing,
            &p,
            &grant.id,
            Some(&grant),
            token,
            grant.expires_at,
        ),
        401,
    );
    status(
        verify_download(Download::Mailing, &p, "other", Some(&grant), token, NOW + 3),
        401,
    );
    p.offers[0].enabled = false;
    status(
        verify_download(
            Download::FreeOffer,
            &p,
            &grant.id,
            Some(&grant),
            token,
            NOW + 3,
        ),
        403,
    );
    let cancel = active.unsubscribe_token.clone().unwrap();
    status(unsubscribe(&id, &secret, Some(active.clone())), 401);
    let cancelled = unsubscribe(&id, &cancel, Some(active)).unwrap();
    assert!(cancelled.record.status == Status::Unsubscribed && cancelled.record.pending.is_none());
    assert!(!subscribers_csv(&[cancelled.record]).contains(EMAIL));
}

#[test]
fn removed_offer_preserves_original_consent_without_a_grant() {
    let mut p = list();
    let (row, secret) = start(&p, NOW);
    let original = p.consent();
    let id = row.id.clone();
    p.offers.clear();
    p.title = "Changed".into();
    let done = confirm(&p, CREATOR, ORIGIN, &id, &secret, Some(row), NOW).unwrap();
    assert!(done.grant.is_none());
    assert!(done.subscriber.reply.get("token").is_none());
    assert_eq!(done.subscriber.record.consent_text.unwrap(), original);
}

#[test]
fn invalid_addresses_config_and_stale_identity_are_rejected() {
    assert_eq!(
        email(&json!("\u{feff}Reader@EXAMPLE.test\u{a0}")).unwrap(),
        EMAIL
    );
    for value in [
        Value::Null,
        json!("x@e."),
        json!("x@@e.t"),
        json!("x@ .t"),
        json!(format!("{}@a.b", "😀".repeat(126))),
    ] {
        status(email(&value), 422);
    }
    let p = list();
    let request = signup(&p, NOW);
    for origin in [
        "file:///tmp/a",
        "javascript:ignored",
        "https://user:pass@app.example.test",
    ] {
        status(request.subscribe(CREATOR, origin, None), 503);
    }
    let (mut row, _) = start(&p, NOW);
    row.email = "other@example.test".into();
    status(request.subscribe(CREATOR, ORIGIN, Some(row)), 503);
    let (mut row, _) = start(&p, NOW);
    row.revision = 9_007_199_254_740_991;
    status(
        signup(&p, NOW + 60_000).subscribe(CREATOR, ORIGIN, Some(row)),
        503,
    );
}

fn studio() -> State {
    State {
        enabled: true,
        galleries: vec![Gallery {
            id: "winter".into(),
            title: "Winter".into(),
            emails: vec![EMAIL.into()],
            asset_ids: vec!["one".into()],
            asset_work_ids: None,
            downloads: false,
            active: true,
            expires_at: None,
        }],
        slots: vec![Slot {
            id: "tuesday".into(),
            package_id: "short".into(),
            starts_at: "2031-02-11T11:00:00-06:00".into(),
            ends_at: "2031-02-11T11:30:00-06:00".into(),
            location: "Room 1".into(),
        }],
        ..State::default()
    }
}
fn challenge(scope: &str) -> (State, String, String) {
    let request = studio()
        .request_code(&json!(EMAIL), scope, "192.0.2.1", NOW)
        .unwrap();
    let notice = request.notice.unwrap();
    let code = notice
        .message
        .split_whitespace()
        .nth(4)
        .unwrap()
        .trim_end_matches('.');
    assert_eq!(code.len(), 6);
    let id = request.reply["challengeId"].as_str().unwrap();
    assert!(request.record.challenges[0].digest.len() == 64);
    assert!(request.reply.get("eligible").is_none());
    (request.record, id.into(), code.into())
}
fn sign_in(scope: &str) -> (State, String) {
    let (state, id, code) = challenge(scope);
    let verified = state.verify_code(&id, &code, NOW).unwrap();
    let token = verified.reply.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !serde_json::to_string(&verified.record)
            .unwrap()
            .contains(&token)
    );
    assert!(verified.record.challenges.is_empty());
    let replay = verified
        .record
        .clone()
        .verify_code(&id, &code, NOW)
        .unwrap();
    status(replay.reply, 401);
    assert_eq!(replay.record.sessions.len(), 1);
    (verified.record, token)
}

#[test]
fn private_access_is_checked_when_issuing_and_consuming_a_code() {
    let (mut allowed, id, code) = challenge("winter");
    let denied = studio()
        .request_code(&json!("unknown@example.test"), "winter", "192.0.2.1", NOW)
        .unwrap();
    assert!(denied.notice.is_none());
    assert!(!denied.record.challenges[0].eligible);
    assert!(denied.reply.get("eligible").is_none());
    assert_eq!(denied.record.requests.len(), 1);
    allowed.galleries[0].emails.clear();
    let attempt = allowed.verify_code(&id, &code, NOW + 1).unwrap();
    status(attempt.reply, 401);
    assert_eq!(attempt.record.challenges[0].attempts, 1);
    assert!(attempt.record.sessions.is_empty());
    let (expired, id, code) = challenge("client-list");
    let attempt = expired.verify_code(&id, &code, NOW + 600_000).unwrap();
    status(attempt.reply, 401);
    assert!(attempt.record.challenges.is_empty());
}

#[test]
fn a_late_delivery_failure_keeps_the_new_code_and_attempt_history() {
    let (state, id, _) = challenge("booking");
    let second = state
        .request_code(&json!(EMAIL), "booking", "192.0.2.1", NOW + 60_000)
        .unwrap();
    let newer = second.reply["challengeId"].as_str().unwrap().to_owned();
    let record = second
        .record
        .failed_delivery(&id, NOW + 60_001)
        .unwrap()
        .record;
    assert_eq!(record.challenges.len(), 1);
    assert_eq!(record.challenges[0].id, newer);
    assert_eq!(record.requests.len(), 2);
    let record = record.failed_delivery(&newer, NOW + 60_002).unwrap().record;
    status(
        record.request_code(&json!(EMAIL), "booking", "192.0.2.1", NOW + 60_003),
        429,
    );
}

#[test]
fn five_failed_attempts_survive_reloads() {
    let (mut state, id, code) = challenge("booking");
    for attempt in 1..=5 {
        let c = state.verify_code(&id, "bad", NOW).unwrap();
        status(c.reply, 401);
        assert_eq!(c.record.challenges[0].attempts, attempt);
        assert_eq!(c.record.revision, c.expected_revision + 1);
        state = serde_json::from_value(serde_json::to_value(c.record).unwrap()).unwrap();
    }
    let verified = state.verify_code(&id, &code, NOW).unwrap();
    status(verified.reply, 401);
    assert_eq!(verified.record.challenges[0].attempts, 5);
    assert!(verified.record.sessions.is_empty());
}

#[test]
fn read_access_tracks_membership_and_does_not_authorize_booking() {
    for scope in ["client-list", "winter"] {
        let (mut state, token) = sign_in(scope);
        assert!(state.gallery("winter", &token, NOW).is_ok());
        status(state.clone().book(&token, &json!({}), NOW), 401);
        status(state.gallery("winter", &token, NOW + 3_600_000), 401);
        state.galleries[0].emails.clear();
        status(state.gallery("winter", &token, NOW), 403);
        state.galleries[0].emails.push(EMAIL.into());
        state.galleries[0].expires_at = Some("invalid".into());
        status(state.gallery("winter", &token, NOW), 403);
        state.galleries[0].expires_at = Some("2027-01-15T08:00:00.000Z".into());
        assert!(!state.galleries[0].active_at(NOW));
        state.galleries[0].expires_at = None;
        let off = state.logout(&token, NOW).unwrap();
        status(off.record.gallery("winter", &token, NOW), 401);
    }
}

#[test]
fn booking_rechecks_availability_and_session_on_each_attempt() {
    let (state, token) = sign_in("booking");
    let form = json!({"name":"  Alex  ","slotId":"tuesday","notes":"  Headshot","email":"spoof@example.test"});
    status(state.gallery("winter", &token, NOW), 401);
    let confirmed = state.clone().book(&token, &form, NOW + 1).unwrap();
    assert_eq!(confirmed.reply.name, "Alex");
    assert_eq!(confirmed.reply.notes, "  Headshot");
    assert_eq!(confirmed.reply.email, EMAIL);
    status(confirmed.record.book(&token, &form, NOW + 2), 409);
    status(
        state.clone().book(
            &token,
            &json!({"name":"😀".repeat(101),"slotId":"tuesday"}),
            NOW,
        ),
        422,
    );
    let mut corrupt = state.clone();
    corrupt.slots[0].starts_at = "invalid".into();
    status(corrupt.book(&token, &form, NOW), 409);
    let out = state.logout(&token, NOW + 2).unwrap();
    status(out.record.book(&token, &form, NOW + 3), 401);
}
