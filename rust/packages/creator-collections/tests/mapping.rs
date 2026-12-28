use serde_json::{Value, json};
use ubeeq_creator_collections::{Scope, mapping::MappingError};

fn row() -> Value {
    json!({"id":"m1","collectionId":"album","accountId":"connection","remoteGalleryId":"g1","authority":"native","execution":"manual","scope":"selected","selections":[{"workId":"w"}],"fieldRules":[{"field":"cover","authority":"platform"}],"role":"full","audience":"audience","reconciliation":"exact","representation":"existing","removalPolicy":"review","enabled":true,"generation":1,"revision":1})
}

#[test]
fn enclosing_scope_cannot_be_overridden() {
    let scope = Scope::authorize("tenant", "creator", true).unwrap();
    let mapping = row();
    let members = ["w"];
    scope.validate_mapping(&mapping, &[], &members).unwrap();
    for key in ["creatorId", "tenantId"] {
        let mut foreign = row();
        foreign[key] = json!("foreign");
        assert_eq!(
            scope.validate_mapping(&foreign, &[], &members),
            Err(MappingError::Settings)
        );
        assert_eq!(
            scope.validate_mapping(&mapping, &[&foreign], &members),
            Err(MappingError::Settings)
        );
    }
}
#[test]
fn disabled_choices_still_validate_selections_and_rules() {
    let scope = Scope::authorize("tenant", "creator", true).unwrap();
    let mut mapping = row();
    mapping["enabled"] = json!(false);
    assert_eq!(
        scope.validate_mapping(&mapping, &[], &[]),
        Err(MappingError::Selection)
    );
    mapping["fieldRules"] = json!([{"field":"cover","authority":"manual"}]);
    assert_eq!(
        scope.validate_mapping(&mapping, &[], &["w"]),
        Err(MappingError::Rules)
    );
}
#[test]
fn ownership_is_independent_of_input_order() {
    let scope = Scope::authorize("tenant", "creator", true).unwrap();
    let mut proposed = row();
    proposed["authority"] = json!("platform");
    let mut old = proposed.clone();
    old["id"] = json!("m0");
    old["remoteGalleryId"] = json!("g0");
    let mut sibling = row();
    sibling["id"] = json!("m2");
    for group in [[&old, &sibling], [&sibling, &old]] {
        assert_eq!(
            scope.validate_mapping(&proposed, &group, &["w"]),
            Err(MappingError::GalleryOwned)
        );
    }
    assert_eq!(
        scope.validate_mapping(&proposed, &[&old], &["w"]),
        Err(MappingError::InboundAuthority)
    );
    old["authority"] = json!("native");
    assert_eq!(
        scope.validate_mapping(&proposed, &[&old], &["w"]),
        Err(MappingError::FieldAuthority)
    );
    old["enabled"] = json!(false);
    scope
        .validate_mapping(&proposed, &[&old, &proposed], &["w"])
        .unwrap();
}
