use serde_json::json;
use ubeeq_creator_works::content_availability;

#[test]
fn ready_hosted_originals_take_precedence_over_derivatives() {
    let work = json!({"origin":{"type":"import","remoteId":"a"}});
    let local = json!({"origin":{"type":"local","remoteId":"a"}});
    let draft = json!({"storage":{"mode":"hosted"},"status":"processing"});
    let remote = json!({"storage":{"mode":"external"},"status":"ready"});
    let preview = json!({"storage":{"mode":"hosted"},"status":"ready","metadata":{"sourceCopyQuality":"display_copy"}});
    let original = json!({"storage":{"mode":"hosted"},"status":"ready"});
    assert_eq!(content_availability(&work, &[]), "external_reference");
    assert_eq!(content_availability(&local, &[]), "metadata_only");
    assert_eq!(
        content_availability(&local, &[draft, remote]),
        "external_reference"
    );
    assert_eq!(
        content_availability(&work, std::slice::from_ref(&preview)),
        "display_copy"
    );
    assert_eq!(
        content_availability(&work, &[preview, original]),
        "original_hosted"
    );
}
