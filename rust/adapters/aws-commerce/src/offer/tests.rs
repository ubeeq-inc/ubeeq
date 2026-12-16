use super::*;
use serde_json::{Value, json};
use ubeeq_commerce::mapping::Actor;

fn manager(actor: &str) -> Manager<'_> {
    Manager::authorize(
        Actor {
            deployment: "tenant",
            subject: "editor",
            owner: actor,
        },
        |a| a.subject == "editor",
    )
    .unwrap()
}

fn fixture() -> Value {
    json!({
        "records":{
            "offer":{"version-2":{
                "id":"version-2","offerId":"series","version":2,"published":true,
                "ownerId":"owner","deploymentId":"tenant","environment":"sandbox",
                "connectionId":"app","merchantId":"merchant","files":["file"],
                "benefits":[{"type":"gallery","resourceId":"full"}]
            }},
            "asset":{"file":{"id":"file","ownerId":"owner","environment":"sandbox",
                "deploymentId":"tenant","state":"available","publicPreview":false}}
        },
        "connections":{"app":{"id":"app","ownerId":"owner","environment":"sandbox",
            "deploymentId":"tenant","state":"verified","acceptsCheckouts":true,"drainingUntil":null,
            "merchantId":"merchant","credentialReference":"unavailable-to-review",
            "retiredCredentialReferences":["previous"]}}
    })
}

fn review(state: Value) -> Result<Option<OfferReview>> {
    let tx = Records {
        deployment: "tenant",
        state: state.clone().into(),
    };
    let result = manager("owner").review_offer(&tx, "version-2");
    assert_eq!(state, tx.state.into_inner());
    result
}

#[test]
fn exact_payment_projection_and_private_files_are_separate() {
    let state = fixture();
    let evidence = review(state.clone()).unwrap().unwrap();
    assert_eq!(
        evidence.snapshot,
        json!({
            "offer":state["records"]["offer"]["version-2"],
            "connection":{"id":"app","merchantId":"merchant"}
        })
    );
    assert_eq!(
        evidence.assets,
        vec![state["records"]["asset"]["file"].clone()]
    );
    let mut state = state;
    state["connections"]["app"]
        .as_object_mut()
        .unwrap()
        .remove("merchantId");
    state["connections"]["app"]["state"] = json!("configured");
    state["records"]["offer"]["version-2"]["merchantId"] = json!("");
    assert_eq!(
        review(state).unwrap().unwrap().snapshot["connection"],
        json!({"id":"app"})
    );
}

#[test]
fn missing_retired_and_cross_creator_versions_cannot_authorize() {
    let mut state = fixture();
    let tx = Records {
        deployment: "tenant",
        state: state.clone().into(),
    };
    assert!(
        manager("other")
            .review_offer(&tx, "version-2")
            .unwrap()
            .is_none()
    );
    assert!(
        manager("owner")
            .review_offer(&tx, "series")
            .unwrap()
            .is_none()
    );
    state["records"]["offer"]["version-2"]["published"] = json!(false);
    assert!(review(state).unwrap().is_none());
    let foreign = Records {
        deployment: "another",
        state: fixture().into(),
    };
    assert!(matches!(
        manager("owner").review_offer(&foreign, "version-2"),
        Err(Error::ForeignScope)
    ));
}

#[test]
fn scoped_eligibility_and_asset_failures_do_not_fall_back() {
    for (path, value) in [
        ("/records/offer/version-2/deploymentId", json!("other")),
        ("/records/offer/version-2/version", json!(0)),
        ("/records/offer/version-2/files", json!(["missing"])),
        ("/records/offer/version-2/connectionId", json!("missing")),
        ("/connections/app/environment", json!("live")),
        ("/connections/app/ownerId", json!("other")),
        ("/connections/app/merchantId", json!("other")),
        ("/connections/app/acceptsCheckouts", json!(false)),
        ("/connections/app/drainingUntil", json!("later")),
        ("/connections/app/state", json!("disconnected")),
        ("/records/asset/file/ownerId", json!("other")),
        ("/records/asset/file/environment", json!("live")),
        ("/records/asset/file/state", json!("retired")),
        ("/records/asset/file/publicPreview", json!(true)),
    ] {
        let mut state = fixture();
        *state.pointer_mut(path).unwrap() = value;
        assert!(review(state).is_err(), "{path}");
    }
}
