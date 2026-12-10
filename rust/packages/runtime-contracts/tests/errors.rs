use serde_json::json;
use ubeeq_runtime_contracts::Error;
#[test]
fn established_external_and_domain_failure_envelopes() {
    assert_eq!(
        Error::external("unknown effect").to_json(),
        json!({"code":null,"status":null,"message":"unknown effect"})
    );
    let e = Error {
        code: Some("REVISION_CONFLICT".into()),
        status: Some(409),
        message: "Refresh before continuing.".into(),
    };
    assert_eq!(
        e.to_json(),
        json!({"code":"REVISION_CONFLICT","status":409,"message":"Refresh before continuing."})
    );
    assert_eq!(e.to_string(), "Refresh before continuing.");
}
