use serde_json::json;
use ubeeq_aws_credit::guards::combine;
#[test]
fn duplicate_point_guards_preserve_both_conditions_and_independent_aliases() {
    let guard = |field, value| json!({"ConditionCheck":{"TableName":"usage","Key":{"PK":"creator","SK":"control"},"ConditionExpression":"((#v = :v))","ExpressionAttributeNames":{"#v":field},"ExpressionAttributeValues":{":v":value}}});
    let combined =
        combine(&[guard("generation", json!(3)), guard("state", json!("OPEN"))]).unwrap();
    assert_eq!(combined.len(), 1);
    let c = &combined[0]["ConditionCheck"];
    assert_eq!(
        c["ConditionExpression"],
        "(#g0_0 = :g0_1) AND (#g1_0 = :g1_1)"
    );
    assert_eq!(c["ExpressionAttributeNames"]["#g1_0"], "state");
    assert_eq!(c["ExpressionAttributeValues"][":g0_1"], 3);
}
#[test]
fn reject_writes_unresolved_unused_and_empty_guards() {
    for input in [
        json!({"Put":{"TableName":"usage","Item":{"PK":"x"}}}),
        json!({"ConditionCheck":{"TableName":"usage","Key":{"PK":"x"},"ConditionExpression":"#missing = :v","ExpressionAttributeValues":{":v":1}}}),
        json!({"ConditionCheck":{"TableName":"usage","Key":{"PK":"x"},"ConditionExpression":"attribute_not_exists(PK)","ExpressionAttributeValues":{":unused":1}}}),
        json!({"ConditionCheck":{"TableName":"usage","Key":{"PK":"x"},"ConditionExpression":"(( ))"}}),
    ] {
        assert!(combine(&[input]).is_err());
    }
}
