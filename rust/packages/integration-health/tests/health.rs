use serde_json::{from_value, json};
use ubeeq_integration_health::{Connection, InvalidClock, LocalTime, TokenStatus, Utc};
const EPOCH: &str = "1970-01-01T00:00:00Z";

#[test]
fn invalid_clocks_and_warning_windows_are_rejected() {
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            Connection::new("connected").project(v, 0.0, &Utc),
            Err(InvalidClock)
        );
        assert_eq!(
            Connection::new("connected").project(0.0, v, &Utc),
            Err(InvalidClock)
        );
    }
    assert_eq!(
        Connection::new("connected").project(0.0, -1.0, &Utc),
        Err(InvalidClock)
    );
}

#[test]
fn thresholds_are_inclusive_and_cooldowns_end_on_the_boundary() {
    let mut connection = Connection::new("connected");
    connection.token_expires_at = Some(EPOCH.into());
    connection.rate_limited_until = Some(EPOCH.into());
    let health = connection.clone().project(0.0, 1.0, &Utc).unwrap();
    assert_eq!(health.state, "authentication_required");
    assert_eq!(health.token.status, TokenStatus::Expired);
    assert!(!health.sync.cooling_down);
    let health = connection.clone().project(-1.0, 1.0, &Utc).unwrap();
    assert_eq!(health.state, "rate_limited");
    assert_eq!(health.token.status, TokenStatus::ExpiresSoon);
    connection.connection_status = "pending_manual_review".into();
    let health = connection.project(-1.0, 0.0, &Utc).unwrap();
    assert_eq!(health.token.status, TokenStatus::Valid);
    assert_eq!(health.state, "pending_manual_review");
    assert!(health.sync.cooling_down);
}

#[test]
fn output_omits_unrecognized_account_and_issue_data() {
    let input = json!({"connectionStatus":"connected","tokenExpiresAt":"unavailable","credential":"private","lastIssue":{
    "code":"delayed","message":"Delayed","remediation":"Wait","providerResponse":"private"}});
    let account: Connection = from_value(input).unwrap();
    let health = account.project(0.0, 0.0, &Utc).unwrap();
    assert_eq!(
        serde_json::to_value(health).unwrap(),
        json!({
    "state":"attention","token":{"status":"unknown","expiresAt":"unavailable","grantedScopes":[]},
    "sync":{"coolingDown":false},"issue":{"code":"delayed","message":"Delayed","remediation":"Wait"}})
    );
}

#[test]
fn zone_less_timestamps_use_the_injected_host_offset() {
    struct East;
    impl LocalTime for East {
        fn to_utc_millis(&self, wall: f64) -> Option<f64> {
            Some(wall - 3_600_000.)
        }
    }
    let mut c = Connection::new("connected");
    c.token_expires_at = Some("1970-01-01T01:00:00".into());
    assert_eq!(
        c.clone().project(0., 0., &East).unwrap().token.status,
        TokenStatus::Expired
    );
    assert_eq!(
        c.project(0., 0., &Utc).unwrap().token.status,
        TokenStatus::Valid
    );
}
