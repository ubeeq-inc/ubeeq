use serde_json::{Value, json};
use ubeeq_collection_publications::{
    Eligibility, Publication, Release, Utc, is_released,
    volume::{Collection, Error, Index, Membership},
};
const NOW: &str = "2026-03-01T05:00:00Z";

fn publication() -> Publication {
    serde_json::from_value(json!({"collectionId":"c","destination":"native","revision":1,
        "release":"scheduled","scheduledAt":"2026-03-01T00:00:00-05:00","audience":"public","scope":"selected",
        "selectedWorkIds":["b","a","c","removed"],"releasedWorkIds":["a","b","removed"],"updatedAt":"old",
        "includedWorkIds":["removed"],"offerId":"offer","extension":{"v":2}})).unwrap()
}
fn rows(values: Vec<Value>) -> Vec<Collection> {
    values
        .into_iter()
        .map(|row| serde_json::from_value(row).unwrap())
        .collect()
}
fn volume(id: &str, parents: &[&str]) -> Value {
    json!({"type":"volume","collectionId":id,"volumeIds":parents,"creatorId":"c","tenantId":"t","status":"published","updatedAt":NOW})
}
#[test]
fn inclusive_release_does_not_authorize_a_new_schedule_or_new_members() {
    let p = publication();
    let ids = ["a", "c", "d", "b"].map(String::from);
    let evidence = [Eligibility {
        work_id: "b".into(),
        allowed: true,
        reason: None,
    }];
    assert!(p.released(NOW, &Utc));
    assert!(!p.released("2026-03-01T04:59:59.999Z", &Utc));
    assert!(!is_released(Release::Published, None, "bad", &Utc));
    assert!(!is_released(Release::Scheduled, Some("bad"), NOW, &Utc));
    assert!(p.clone().plan(&ids, &evidence, NOW, &Utc).is_err());
    let applied = p.evaluate(&ids, &evidence, NOW, &Utc).unwrap();
    assert_eq!(applied.included_work_ids, ["b"]);
    assert_eq!(applied.released_work_ids, ["a", "b"]);
    assert_eq!(applied.release, Release::Scheduled);
    assert_eq!(applied.excluded[0].work_id, "a");
    assert_eq!(applied.excluded[1].work_id, "c");
    assert_eq!(applied.excluded.len(), 2);
    assert_eq!(applied.published_at.as_deref(), Some(NOW));
    assert_eq!(applied.extensions["extension"]["v"], 2);
    assert_eq!(applied.extensions["offerId"], "offer");
}

#[test]
fn invalid_identity_and_ambiguous_members_never_form_a_release() {
    let mut p = publication();
    p.release = Release::Published;
    p.selected_work_ids.clear();
    p.released_work_ids.clear();
    let ids = ["a".into(), "a".into()];
    assert!(p.clone().plan(&ids, &[], NOW, &Utc).is_err());
    for field in ["collectionId", "destination", "audience"] {
        let mut record = json!(p);
        record[field] = json!("");
        assert!(
            serde_json::from_value::<Publication>(record)
                .unwrap()
                .plan(&[], &[], NOW, &Utc)
                .is_err()
        );
    }
    for revision in [0, 9_007_199_254_740_992] {
        p.revision = revision;
        assert!(p.clone().plan(&[], &[], NOW, &Utc).is_err());
    }
}

#[test]
fn direct_pins_win_and_shared_children_are_expanded_once() {
    let graph = rows(vec![
        volume("root", &[]),
        volume("c", &["a", "b"]),
        volume("b", &["root"]),
        volume("a", &["root"]),
    ]);
    let member = |id: &str, work: &str, position| Membership {
        collection_id: id.to_owned(),
        work_id: work.to_owned(),
        position,
        added_at: "original".into(),
        representation_id: Some(id.to_owned()),
    };
    let members = [
        member("a", "one", 1),
        member("root", "one", 4),
        member("c", "three", 2),
        member("c", "two", 0),
        member("b", "four", 1),
    ];
    let index = Index::new("t", "c", &graph, &members, str::cmp).unwrap();
    let resolved = index.resolve("root").unwrap();
    assert_eq!(resolved.collection_ids, ["root", "a", "c", "b"]);
    assert_eq!(resolved.members[0], members[1]);
    assert_eq!(
        resolved
            .members
            .iter()
            .map(|m| m.work_id.as_str())
            .collect::<Vec<_>>(),
        ["one", "two", "three", "four"]
    );
    for (i, m) in resolved.members.iter().enumerate().skip(1) {
        assert_eq!(m.collection_id, "root");
        assert_eq!(m.position, i as u64);
        assert_eq!(m.added_at, NOW);
        assert!(m.representation_id.is_none());
    }
}
#[test]
fn reject_cycles_unavailable_children_and_mixed_authority() {
    let graph = rows(vec![volume("a", &["b"]), volume("b", &["a"])]);
    let index = Index::new("t", "c", &graph, &[], str::cmp).unwrap();
    assert_eq!(index.resolve("a"), Err(Error::Cycle));
    for key in ["creatorId", "tenantId"] {
        let mut child = volume("b", &["a"]);
        child[key] = json!("other");
        let graph = rows(vec![volume("a", &[]), child]);
        assert!(matches!(
            Index::new("t", "c", &graph, &[], str::cmp),
            Err(Error::InvalidInventory)
        ));
    }
    for field in ["deletedAt", "archivedAt", "managementState", "status"] {
        let mut b = volume("b", &["a"]);
        b[field] = json!("archived");
        let graph = rows(vec![volume("a", &[]), b]);
        assert_eq!(
            Index::new("t", "c", &graph, &[], str::cmp)
                .unwrap()
                .resolve("a"),
            Err(Error::Unavailable)
        );
    }
}
#[test]
fn deeply_nested_volumes_do_not_depend_on_call_stack_depth() {
    let mut all = vec![volume("0", &[])];
    for i in 1..10_000 {
        all.push(volume(&i.to_string(), &[&(i - 1).to_string()]));
    }
    let graph = rows(all);
    let index = Index::new("t", "c", &graph, &[], str::cmp).unwrap();
    assert_eq!(index.resolve("0").unwrap().collection_ids.len(), 10_000);
}

#[test]
fn only_corresponding_works_are_eligible_and_a_hold_overrides_a_live_alias() {
    let aliases = ["regional".to_string()];
    let native = ubeeq_collection_publications::Native { aliases: &aliases };
    let row = json!({"creatorId":"a","workId":"w","destination":"regional","status":"live","visibility":"public"});
    let list = std::slice::from_ref(&row);
    assert!(
        native
            .eligibility("w", "a", "ready", "native", list, true)
            .allowed
    );
    assert!(
        !native
            .eligibility("w", "a", "ready", "native", list, false)
            .allowed
    );
    assert!(
        !native
            .eligibility("unrelated", "a", "ready", "native", list, true)
            .allowed
    );
    assert!(
        !native
            .eligibility("w", "other", "ready", "native", list, true)
            .allowed
    );
    assert!(
        !native
            .eligibility("w", "a", "ready", "unknown", list, true)
            .allowed
    );
}
