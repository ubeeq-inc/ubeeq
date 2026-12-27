use serde_json::{Value, json};
use ubeeq_deviantart::{
    gallery::Scope,
    history::{Error, Journal},
};
const NOW: &str = "2025-01-03T01:02:03Z";
fn scope() -> Scope<'static> {
    Scope {
        tenant: "tenant",
        creator: "creator",
        work: "work",
        account: "artist",
    }
}
fn row(status: &str) -> Value {
    json!({"tenantId":"tenant","creatorId":"creator","workId":"work","publicationId":"post",
           "destination":"deviantart","integrationAccountId":"artist","status":status,
           "sync":{"status":"local_newer"},"providerData":{"metadataReviewRequired":true},"updatedAt":"2025-01-01T00:00:00Z"})
}
fn job(id: &str, kind: &str, status: &str, day: u8) -> Value {
    json!({"externalAccountId":"artist","externalSyncJobId":id,"type":kind,"status":status,
           "payload":{"assetId":"work","externalPublicationId":"post"},
           "createdAt":format!("2025-01-{day:02}T00:00:00Z")})
}
fn remote() -> Value {
    json!({"externalAccountId":"artist","externalPublicationId":"post","assetId":"work",
        "rawMetadataJson":{"feature":false,"artist_comments":"captured","galleryMembershipKnown":true},
        "syncStatus":"active","externalTags":["blue"],"externalCollectionIds":["gallery"]})
}

#[test]
fn terminal_result_requires_the_latest_matching_write() {
    let a = job("first", "publish", "failed", 1);
    let mut wrong = job("wrong", "publish", "successful", 3);
    wrong["payload"]["assetId"] = json!("other");
    let status = job("status", "publication_status_sync", "successful", 4);
    let latest = job("next", "remote_update", "processing", 2);
    let p = row("publishing");
    let input = [a.clone(), status, wrong];
    let view = Journal::load(scope(), &input)
        .unwrap()
        .project(&p, None, None, NOW)
        .unwrap();
    assert_eq!(view.view["status"], "failed");
    assert_eq!(view.view["sync"]["errorCode"], "PUBLICATION_STOPPED");
    assert!(view.repair.is_none());
    for input in [[latest.clone(), a.clone()], [a, latest]] {
        assert_eq!(
            Journal::load(scope(), &input)
                .unwrap()
                .project(&p, None, None, NOW)
                .unwrap()
                .view,
            p
        );
    }
}

#[test]
fn reject_unscoped_duplicate_and_cross_work_evidence() {
    let mut j = job("a", "publish", "failed", 1);
    assert!(matches!(
        Journal::load(scope(), &[j.clone(), j.clone()]),
        Err(Error::AmbiguousIdentity)
    ));
    j["externalAccountId"] = json!("other");
    assert!(matches!(
        Journal::load(scope(), &[j]),
        Err(Error::WrongScope)
    ));
    let view = Journal::load(scope(), &[]).unwrap();
    for key in [
        "tenantId",
        "creatorId",
        "workId",
        "integrationAccountId",
        "destination",
        "contentRestoreId",
    ] {
        let mut p = row("live");
        p[key] = json!("other");
        assert_eq!(view.project(&p, None, None, NOW), Err(Error::WrongScope));
        assert_eq!(view.intent(&p, &[]), Err(Error::WrongScope));
    }
    for key in [
        "tenantId",
        "assetId",
        "externalAccountId",
        "externalPublicationId",
        "contentRestoreId",
    ] {
        let mut copy = remote();
        copy[key] = json!("other");
        assert_eq!(
            view.project(&row("live"), None, Some(&copy), NOW),
            Err(Error::WrongScope)
        );
    }
}

#[test]
fn retry_exposes_only_review_evidence_and_never_the_job_body() {
    let mut j = job("a", "remote_update", "retry_scheduled", 1);
    j["attemptCount"] = json!(0);
    j["errorCode"] = json!("REMOTE_UPDATE_VERIFYING");
    j["payload"]["tags"] = json!(["never-return"]);
    j["payload"]["title"] = json!("never-return");
    j["payload"]["accessToken"] = json!("never-return");
    j["payload"]["_previousPublicationWrite"] = json!("never-return");
    j["payload"]["verificationBackoff"] = json!({"acceptedAt":"then","attemptToken":"never-return","issue":{"kind":"metadata_mismatch","debug":"never-return"}});
    j["payload"]["tagMismatch"] = json!({"missingTags":["blue"],"other":"never-return"});
    let mut p = row("live");
    p["providerData"]["metadataRetryJobId"] = json!("a");
    p["sync"] = json!({"status":"error","errorMessage":"previous"});
    let projection = Journal::load(scope(), &[j])
        .unwrap()
        .project(&p, None, None, NOW)
        .unwrap();
    let summary = &projection.view["providerData"]["metadataRetry"];
    assert_eq!(summary["fields"], json!(["tags", "title"]));
    assert_eq!(summary["verifying"], true);
    assert_eq!(summary["waitingForPreviousUpdate"], true);
    assert_eq!(summary["acceptedAt"], "then");
    assert_eq!(projection.view["sync"], json!({"status":"local_newer"}));
    assert!(!projection.view.to_string().contains("never-return"));
    assert_eq!(p["sync"]["status"], "error");
    assert!(projection.repair.is_none());
}

#[test]
fn exact_job_links_never_borrow_another_publications_result() {
    let mut p = row("draft");
    p["providerData"] = json!({"publicationStatusJobId":"read","stashLabelUpdateJobId":"label","metadataRetryJobId":"other"});
    let mut check = job("read", "publication_status_sync", "successful", 2);
    check["payload"]["statusRefreshResult"] = json!("draft");
    let mut label = job("label", "remote_update", "queued", 3);
    label["payload"]["defaultLabels"] = json!([]);
    let mut wrong = job("other", "remote_update", "processing", 3);
    wrong["payload"]["externalPublicationId"] = json!("other");
    let actual = Journal::load(scope(), &[check, label, wrong])
        .unwrap()
        .project(&p, None, None, NOW)
        .unwrap();
    let data = &actual.view["providerData"];
    assert_eq!(data["stashLabelUpdateStatus"], "queued");
    assert_eq!(data["publicationStatusCheck"]["outcome"], "draft");
    assert!(data.get("metadataRetry").is_none());
    assert!(actual.repair.is_none());
}

#[test]
fn late_tag_evidence_proposes_only_a_local_conditional_repair() {
    let mut p = row("draft");
    p["sync"] =
        json!({"status":"error","errorCode":"preflight_blocked","errorMessage":"Invalid TAGS"});
    let mut j = job("a", "remote_update", "processing", 1);
    j["payload"]["tagMode"] = json!("replace");
    let input = [j];
    let journal = Journal::load(scope(), &input).unwrap();
    let projection = journal.project(&p, None, None, NOW).unwrap();
    let repaired = projection.repair.unwrap();
    assert_eq!(repaired["status"], "draft");
    assert_eq!(repaired["providerData"]["stashTagReplacementJobId"], "a");
    assert_eq!(
        repaired["providerData"]["stashTagsAcceptedUnverified"],
        false
    );
    assert_eq!(repaired["sync"], json!({"status":"local_newer"}));
    assert_eq!(repaired["updatedAt"], NOW);
    assert!(
        journal
            .project(&repaired, None, None, NOW)
            .unwrap()
            .repair
            .is_none()
    );
    p["status"] = json!("live");
    let live = journal.project(&p, None, None, NOW).unwrap();
    let repair = live.repair.unwrap();
    assert_eq!(repair["providerData"]["metadataRetryJobId"], "a");
    assert!(repair["providerData"].get("metadataRetry").is_none());
    assert_eq!(
        live.view["providerData"]["metadataRetry"]["status"],
        "processing"
    );
}

#[test]
fn review_requires_known_metadata_and_current_remote_copy() {
    let mut p = row("live");
    p["providerData"]["pendingDescriptionUpdate"] = json!({"next":"unknown"});
    let mut old = remote();
    let journal = Journal::load(scope(), &[]).unwrap();
    let view = |record: &Value| {
        journal
            .project(&p, Some(&json!({"tags":["blue"]})), Some(record), NOW)
            .unwrap()
            .view
    };
    let same = view(&old);
    assert_eq!(same["sync"]["status"], "in_sync");
    assert!(
        same["providerData"]
            .get("pendingDescriptionUpdate")
            .is_none()
    );
    assert_eq!(same["providerData"]["observedDescription"], "captured");
    assert_eq!(
        same["providerData"]["externalCollectionIds"],
        json!(["gallery"])
    );
    assert_eq!(same["providerData"]["feature"], false);
    old["externalTags"] = json!(["gold"]);
    assert_eq!(
        view(&old)["providerData"]["metadataMatchesPublished"],
        false
    );
    old["syncStatus"] = json!("missing");
    assert_eq!(view(&old)["providerData"]["metadataReviewRequired"], true);
}

#[test]
fn observation_must_be_unambiguous_recent_and_never_replace_an_edited_gallery() {
    let mut p = row("live");
    p["providerData"] = json!({"lastPublicationStatusCheckedAt":NOW,"externalCollectionIds":["gallery"],"feature":true});
    let mut intent = row("draft");
    intent.as_object_mut().unwrap().remove("publicationId");
    intent["desiredStatus"] = json!("draft");
    intent["galleryExternalCollectionIds"] = json!([]);
    let journal = Journal::load(scope(), &[]).unwrap();
    let verified = journal.intent(&intent, std::slice::from_ref(&p)).unwrap();
    assert_eq!(verified["desiredStatus"], "live");
    assert_eq!(verified["galleryFeature"], true);
    let mut other = p.clone();
    other["publicationId"] = json!("other");
    assert_eq!(
        journal.intent(&intent, &[p.clone(), other]).unwrap(),
        intent
    );
    intent["gallerySelectionEditedAt"] = json!(NOW);
    p["providerData"]["lastPublicationStatusCheckedAt"] = json!("2024-01-01T00:00:00Z");
    assert_eq!(journal.intent(&intent, &[p]).unwrap(), intent);
}
