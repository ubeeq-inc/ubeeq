use serde_json::json;
use ubeeq_runtime_contracts::identity::{fingerprint, fingerprint_by};

#[test]
fn comparator_applies_at_every_depth_and_skips_array_indices() {
    let value = json!({"Z":[{"10":1e-7,"2":0,"a":2,"B":1}],"a":0});
    let normal = fingerprint_by(&value, |a, b| a.encode_utf16().cmp(b.encode_utf16()));
    assert_eq!(normal, fingerprint(&value));
    let reversed = fingerprint_by(&value, |a, b| {
        assert!(a.parse::<u32>().is_err() && b.parse::<u32>().is_err());
        b.cmp(a)
    });
    // SHA-256 of the corresponding JSON.stringify fixture with each order.
    assert_eq!(
        normal,
        "c3bbf589b6a9e773d3c795ee54da605e1ba5929fb66f9d7955236b3aa9b01c00"
    );
    assert_eq!(
        reversed,
        "0af109ed80b92a639749259f98b99c8083ac79e061d794b951f70b98e3b6d075"
    );
}
