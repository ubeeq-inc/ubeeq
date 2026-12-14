use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command, thread};
use time::OffsetDateTime;
use ubeeq_commerce::Error;
use ubeeq_local_commerce::{attach_account_customer, my_access};
fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap()
}
struct Fixture {
    dir: PathBuf,
    expected: Value,
}
impl Fixture {
    fn new() -> Self {
        Self::scenario("static")
    }
    fn scenario(mode: &str) -> Self {
        let output = Command::new("node")
            .arg("tests/reference.mjs")
            .arg(mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: Value = serde_json::from_slice(&output.stdout).unwrap();
        let dir = PathBuf::from(expected["dir"].as_str().unwrap());
        Self { dir, expected }
    }
    fn open(&self) -> Connection {
        Connection::open(self.dir.join("rust.sqlite")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for file in ["rust.sqlite", "node.sqlite"] {
            let _ = std::fs::remove_file(self.dir.join(file));
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}
fn records(db: &Connection) -> Vec<Value> {
    db.prepare("SELECT kind,payload FROM commerce_records ORDER BY kind,id")
        .unwrap()
        .query_map([], |r| {
            let row: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap();
            Ok(json!([r.get::<_, String>(0)?, row]))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
fn normalized(mut rows: Vec<Value>) -> Vec<Value> {
    for item in &mut rows {
        if item[0] == "audit" || item[1]["kind"] == "discord" {
            let id = item[1]["id"].as_str().unwrap();
            assert_eq!(id.len(), 36);
            item[1]["id"] = json!("generated");
        }
    }
    rows.sort_by_key(|r| {
        (
            r[0].to_string(),
            r[1]["id"].to_string(),
            r[1]["resourceId"].to_string(),
        )
    });
    rows
}
#[test]
fn concurrent_claim_and_reopen_match_service() {
    let f = Fixture::new();
    let start = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let mut db = f.open();
                start.wait();
                assert_eq!(
                    my_access(&mut db, "tenant", "member", now).unwrap(),
                    f.expected["access"]
                );
            });
        }
    });
    let mut db = f.open();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now).unwrap(),
        f.expected["access"]
    );
    assert_eq!(
        my_access(&mut db, "tenant", "first-visit", now).unwrap(),
        json!({"entitlements":[],"assets":[]})
    );
    for email in ["New@Example.invalid", "new@example.invalid"] {
        attach_account_customer(&mut db, "tenant", "first-visit", "user", email, now).unwrap();
    }
    assert_eq!(
        attach_account_customer(
            &mut db,
            "tenant",
            "first-visit",
            "other",
            "different@example.invalid",
            now
        ),
        Err(Error::IdentityConflict)
    );
    assert_eq!(
        attach_account_customer(
            &mut db,
            "tenant",
            "first-visit",
            "user",
            "bad email@example.invalid",
            now
        ),
        Err(Error::InvalidEmail)
    );
    assert_eq!(
        normalized(records(&db)),
        normalized(f.expected["rows"].as_array().unwrap().clone())
    );
    let unique: Vec<Value> = db
        .prepare("SELECT kind,key,record_id FROM commerce_uniques ORDER BY key")
        .unwrap()
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ]))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(json!(unique), f.expected["unique"]);
}
#[test]
fn late_failure_rolls_back_all_effects() {
    let f = Fixture::new();
    let mut db = f.open();
    let before = records(&db);
    db.execute_batch("CREATE TRIGGER fail_claim BEFORE INSERT ON commerce_records WHEN NEW.kind='audit' BEGIN SELECT RAISE(ABORT,'fixture'); END").unwrap();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now),
        Err(Error::Storage)
    );
    assert_eq!(records(&db), before);
    db.execute_batch("DROP TRIGGER fail_claim").unwrap();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now).unwrap(),
        f.expected["access"]
    );
}
#[test]
fn scope_errors_do_not_claim() {
    let f = Fixture::new();
    let mut db = f.open();
    assert_eq!(
        my_access(&mut db, "tenant", "", now),
        Err(Error::AuthenticationRequired)
    );
    assert_eq!(
        my_access(&mut db, "other", "member", now).unwrap(),
        json!({"entitlements":[],"assets":[]})
    );
    db.execute(
        "UPDATE commerce_records SET owner='unrelated' WHERE kind='offer' AND id='original'",
        [],
    )
    .unwrap();
    let before = records(&db);
    assert_eq!(
        my_access(&mut db, "tenant", "member", now),
        Err(Error::ForeignScope)
    );
    assert_eq!(records(&db), before);
}

use ubeeq_local_commerce::{CollectionSource, access_with_refresh};
struct Source<'a> {
    prepared: &'a Value,
    race: Option<Connection>,
    calls: usize,
    eligible: bool,
}
impl CollectionSource for Source<'_> {
    type Guard = ();
    fn lock(&mut self, scope: &Value) -> ubeeq_commerce::Result<()> {
        assert_eq!(scope["ownerId"], "creator");
        assert_eq!(scope["environment"], "sandbox");
        self.eligible = false;
        Ok(())
    }
    fn assert_eligible(&mut self, current: &Value) -> ubeeq_commerce::Result<()> {
        assert_eq!(current["offerId"], "logical");
        assert_eq!(current["environment"], "sandbox");
        self.eligible = true;
        Ok(())
    }
    fn prepare(&mut self, current: &Value) -> ubeeq_commerce::Result<Option<Value>> {
        assert!(self.eligible);
        self.calls += 1;
        if let Some(db) = self.race.take() {
            let mut winner = current.clone();
            winner["version"] = json!(50);
            winner["id"] = json!("winner");
            db.execute("INSERT INTO commerce_records(deployment,kind,id,owner,environment,payload) VALUES('tenant','offer','winner','creator','sandbox',?)",[winner.to_string()]).unwrap();
        }
        Ok(Some(self.prepared.clone()))
    }
}

#[test]
fn refresh_matches_node_for_replay_removal_restore_and_failure() {
    for mode in ["refresh", "restore", "invalid", "unclaimed"] {
        let f = Fixture::scenario(mode);
        let mut db = f.open();
        let mut source = Source {
            prepared: &f.expected["prepared"],
            calls: 0,
            race: None,
            eligible: false,
        };
        let initial = access_with_refresh(&mut db, "tenant", "member", now, &mut source).unwrap();
        assert_eq!(initial, f.expected["access"], "{mode}");
        if mode == "restore" {
            source.prepared = &f.expected["restored"];
        }
        let repeated = access_with_refresh(&mut db, "tenant", "member", now, &mut source).unwrap();
        assert_eq!(repeated, f.expected["repeated"], "{mode}");
        assert_eq!(source.calls, 2);
        let actual = normalized(records(&db));
        let expected = normalized(f.expected["rows"].as_array().unwrap().clone());
        for (a, b) in actual.iter().zip(&expected) {
            assert_eq!(a, b, "{mode}");
        }
        assert_eq!(actual.len(), expected.len(), "{mode}");
    }
}
#[test]
fn concurrent_publication_is_never_overwritten() {
    let f = Fixture::scenario("refresh");
    let mut db = f.open();
    let mut source = Source {
        prepared: &f.expected["prepared"],
        calls: 0,
        race: Some(f.open()),
        eligible: false,
    };
    access_with_refresh(&mut db, "tenant", "member", now, &mut source).unwrap();
    let rows = records(&db);
    assert!(
        rows.iter()
            .any(|r| r[0] == "offer" && r[1]["id"] == "winner")
    );
    assert!(rows.iter().any(
        |r| r[0] == "audit" && r[1]["action"] == "operations.collection_content_refresh_failed"
    ));
    assert!(
        !rows
            .iter()
            .any(|r| r[1]["objectId"] == "new-object" || r[1]["contentSourceRevision"] == "first")
    );
}

struct Images {
    data: Value,
    writes: Vec<Value>,
    change: Option<&'static str>,
}
use ubeeq_commerce::{Result as CommerceResult, contents};
impl contents::Catalogue for Images {
    fn tenant(&self) -> &str {
        "tenant"
    }
    fn owner(&self) -> &str {
        "creator"
    }
    fn creator_allowed(&mut self) -> CommerceResult<bool> {
        Ok(self.change != Some("creator"))
    }
    fn collections(&mut self) -> CommerceResult<Vec<Value>> {
        Ok(self.data["roots"].as_array().unwrap().clone())
    }
    fn members(&mut self, id: &str) -> CommerceResult<Vec<Value>> {
        Ok(self.data["members"][id].as_array().unwrap().clone())
    }
    fn work(&mut self, id: &str) -> CommerceResult<Option<Value>> {
        Ok(Some(self.data["works"][id].clone()))
    }
    fn allowed(&mut self, _: &Value) -> CommerceResult<bool> {
        Ok(self.change != Some("denied")
            && !(self.change == Some("policy") && !self.writes.is_empty()))
    }
    fn assets(&mut self, id: &str) -> CommerceResult<Vec<Value>> {
        Ok(self.data["sources"][id].as_array().unwrap().clone())
    }
    fn read_source(&mut self, asset: &Value) -> CommerceResult<Vec<u8>> {
        Ok(asset["assetId"].as_str().unwrap().as_bytes().to_vec())
    }
    fn put_private_version(
        &mut self,
        asset: &str,
        object: &Value,
        body: &[u8],
    ) -> CommerceResult<String> {
        let mut saved = object.clone();
        match self.change {
            Some("versioned") => saved["versionId"] = json!(format!("opaque+/{asset}")),
            Some("unversioned") => saved["versionId"] = json!("null"),
            _ => {}
        }
        self.put_private(&saved, body)?;
        Ok(saved["versionId"].as_str().unwrap().into())
    }
    fn put_private(&mut self, object: &Value, body: &[u8]) -> CommerceResult<()> {
        self.writes
            .push(json!([object, std::str::from_utf8(body).unwrap()]));
        match self.change {
            Some("root") => self.data["roots"][0]["revision"] = json!(99),
            Some("work") => self.data["works"]["a"]["revision"] = json!(99),
            Some("asset") => self.data["sources"]["a"][0]["storage"]["key"] = json!("changed"),
            Some("unknown") => return Err(Error::Storage),
            _ => {}
        }
        Ok(())
    }
}
impl CollectionSource for Images {
    type Guard = ();
    fn lock(&mut self, _: &Value) -> CommerceResult<()> {
        Ok(())
    }
    fn assert_eligible(&mut self, v: &Value) -> CommerceResult<()> {
        assert_eq!(v["ownerId"], "creator");
        Ok(())
    }
    fn prepare(&mut self, v: &Value) -> CommerceResult<Option<Value>> {
        contents::prepare(self, v)
    }
}
#[test]
fn image_refresh_and_private_writes_match_node() {
    compare_images("images", None);
}
#[test]
fn provider_versions_match_node_in_persisted_assets_and_access() {
    compare_images("versioned", Some("versioned"));
}
fn compare_images(mode: &str, change: Option<&'static str>) {
    let f = Fixture::scenario(mode);
    let mut db = f.open();
    let mut images = Images {
        data: f.expected["catalogue"].clone(),
        writes: vec![],
        change,
    };
    for key in ["access", "repeated"] {
        let result = access_with_refresh(&mut db, "tenant", "member", now, &mut images).unwrap();
        assert_eq!(result, f.expected[key]);
        assert_eq!(images.writes.len(), 3);
        assert_eq!(json!(images.writes), f.expected["writes"]);
    }
    assert_eq!(
        normalized(records(&db)),
        normalized(f.expected["rows"].as_array().unwrap().clone())
    );
}
#[test]
fn preparation_denials_and_stale_reads() {
    let f = Fixture::scenario("images");
    let offer = json!({"ownerId":"creator","collectionRoots":["collection"]});
    for (change, error, writes) in [
        ("unversioned", Error::Storage, 1),
        ("creator", Error::CollectionUnavailable, 0),
        ("denied", Error::WorkUnavailable, 0),
        ("root", Error::StaleCollection, 3),
        ("work", Error::StaleWork, 3),
        ("asset", Error::StaleWork, 3),
        ("policy", Error::StaleWork, 3),
        ("unknown", Error::Storage, 1),
    ] {
        let mut images = Images {
            data: f.expected["catalogue"].clone(),
            writes: vec![],
            change: Some(change),
        };
        assert_eq!(
            contents::prepare(&mut images, &offer),
            Err(error),
            "{change}"
        );
        assert_eq!(images.writes.len(), writes);
    }
}

#[test]
fn failed_refresh_audit_rolls_back_new_content_but_keeps_private_write_evidence() {
    let f = Fixture::scenario("images");
    let mut db = f.open();
    db.execute_batch(
        "CREATE TRIGGER reject_refresh BEFORE INSERT ON commerce_records
   WHEN NEW.kind='audit' AND json_extract(NEW.payload,'$.action')='collection.contents.updated'
   BEGIN SELECT RAISE(ABORT,'fixture'); END",
    )
    .unwrap();
    let mut images = Images {
        data: f.expected["catalogue"].clone(),
        writes: vec![],
        change: None,
    };
    let snapshot = |db: &Connection| {
        records(db)
            .into_iter()
            .filter(|r| {
                r[0] == "offer"
                    || r[0] == "purchase"
                    || (r[0] == "asset" && r[1]["source"].is_object())
                    || !r[1]["purchaseId"].is_null()
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot(&db);
    let prior = access_with_refresh(&mut db, "tenant", "member", now, &mut images).unwrap();
    assert_eq!(images.writes.len(), 3);
    let rows = records(&db);
    assert_eq!(snapshot(&db), before);
    assert!(
        rows.iter()
            .any(|r| r[1]["action"] == "operations.collection_content_refresh_failed")
    );
    assert!(
        prior["entitlements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == "paid-paid")
    );
    db.execute_batch("DROP TRIGGER reject_refresh").unwrap();
    access_with_refresh(&mut db, "tenant", "member", now, &mut images).unwrap();
    assert_eq!(images.writes[0..3], images.writes[3..6]);
    assert_eq!(
        records(&db)
            .iter()
            .filter(|r| r[1]["action"] == "collection.contents.updated")
            .count(),
        1
    );
}

#[test]
fn implicit_gallery_and_explicit_roots_have_distinct_missing_behavior() {
    let f = Fixture::scenario("images");
    let mut images = Images {
        data: f.expected["catalogue"].clone(),
        writes: vec![],
        change: None,
    };
    let mut offer =
        json!({"ownerId":"creator","benefits":[{"type":"gallery","resourceId":"missing"}]});
    assert_eq!(contents::prepare(&mut images, &offer), Ok(None));
    offer["collectionRoots"] = json!(["missing"]);
    assert_eq!(
        contents::prepare(&mut images, &offer),
        Err(Error::CollectionUnavailable)
    );
    offer["collectionRoots"] = json!(["collection"]);
    offer["ownerId"] = json!("other");
    assert_eq!(
        contents::prepare(&mut images, &offer),
        Err(Error::ForeignScope)
    );
    offer["ownerId"] = json!("creator");
    offer["billing"] = json!("month");
    assert_eq!(contents::prepare(&mut images, &offer), Ok(None));
    assert!(images.writes.is_empty());
}

#[test]
fn history_matches_node_before_and_after_gift_claim() {
    let f = Fixture::scenario("history");
    let mut db = f.open();
    let read = |db: &mut Connection| ubeeq_local_commerce::history(db, "tenant", "member", now);
    let first = read(&mut db).unwrap();
    assert_eq!(first, f.expected["history"]);
    assert_eq!(
        first["purchases"][0]["discordInvites"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        first["purchases"][0]["files"],
        json!([{"id":"file","label":"File"}])
    );
    assert_eq!(first["gifts"].as_array().unwrap().len(), 1);
    let before = records(&db);
    let again = read(&mut db).unwrap();
    assert_eq!(again["gifts"], first["gifts"]);
    assert_eq!(records(&db), before);
    assert_eq!(
        ubeeq_local_commerce::history(&mut db, "tenant", "stranger", now).unwrap(),
        json!({"purchases":[],"gifts":[]})
    );
}

#[test]
fn foreign_assets_are_never_disclosed_and_gift_claim_rolls_back() {
    let f = Fixture::new();
    let mut db = f.open();
    assert_eq!(db.execute("UPDATE commerce_records SET owner='other',payload=json_set(payload,'$.ownerId','other') WHERE kind='asset' AND id='file'",[]).unwrap(),1);
    let before = records(&db);
    assert_eq!(
        ubeeq_local_commerce::history(&mut db, "tenant", "member", now),
        Err(Error::ForeignScope)
    );
    assert_eq!(records(&db), before);
    let access = my_access(&mut db, "tenant", "member", now).unwrap();
    assert!(
        !access["assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == "file")
    );
}

#[test]
fn member_library_rechecks_customer_after_external_preparation() {
    use ubeeq_commerce::member::{
        Config,
        session::{library::View, recovery::Actor},
    };
    struct Erase(Connection);
    impl CollectionSource for Erase {
        type Guard = ();
        fn lock(&mut self, _: &Value) -> ubeeq_commerce::Result<()> {
            Ok(())
        }
        fn assert_eligible(&mut self, _: &Value) -> ubeeq_commerce::Result<()> {
            Ok(())
        }
        fn prepare(&mut self, _: &Value) -> ubeeq_commerce::Result<Option<Value>> {
            self.0.execute("UPDATE commerce_records SET payload=json_set(payload,'$.erasedAt','2024-01-31T12:34:56.789Z') WHERE kind='customer'",[]).unwrap();
            Ok(None)
        }
    }
    for view in [View::History, View::Access] {
        let f = Fixture::new();
        let mut db = f.open();
        let result = ubeeq_local_commerce::customer_library(
            &mut db,
            "tenant",
            &"x".repeat(32),
            &Config::default(),
            Actor::Standard {
                user: "member",
                subject: "member",
            },
            view,
            &mut Erase(f.open()),
            now,
        );
        assert_eq!(result, Err(Error::CustomerErased));
        assert!(
            records(&db)
                .iter()
                .any(|r| r[0] == "gift" && r[1]["id"] == "gift" && r[1]["state"] == "pending")
        );
    }
}

#[test]
fn history_rejects_a_subscription_for_another_customer() {
    let f = Fixture::scenario("history");
    let mut db = f.open();
    let changed = db.execute(
        "UPDATE commerce_records SET payload=json_set(payload,'$.customerId','other') WHERE kind='checkout' AND id='order'",
        [],
    ).unwrap();
    assert_eq!(changed, 1);
    let before = records(&db);
    assert_eq!(
        ubeeq_local_commerce::history(&mut db, "tenant", "member", now),
        Err(Error::ForeignScope)
    );
    assert_eq!(records(&db), before);
}

#[test]
fn reviewed_snapshot_rejects_reordered_members_before_and_after_puts() {
    let f = Fixture::scenario("images");
    let scope = json!({"deploymentId":"tenant","ownerId":"creator","environment":"sandbox"});
    let reviewed = json!({"collectionId":"collection","revision":2,"workIds":["a","b"]});
    for change in ["none", "before", "during"] {
        let mut images = Images {
            data: f.expected["catalogue"].clone(),
            writes: vec![],
            change: None,
        };
        images.data["roots"][0]["creatorId"] = json!("creator");
        if change == "before" {
            images.data["members"]["collection"][0]["position"] = json!(0);
        }
        let result = contents::prepare_reviewed(
            &mut images,
            &scope,
            std::slice::from_ref(&reviewed),
            |store, asset| {
                use contents::Catalogue;
                store.put_private(asset.object(), asset.bytes())?;
                if change == "during" {
                    store.data["members"]["collection"][0]["position"] = json!(0);
                }
                Ok(
                    json!({"deploymentId":"tenant","ownerId":"creator","environment":"sandbox","id":asset.object()["checksum"],"state":"available","publicPreview":false}),
                )
            },
        );
        if change == "none" {
            assert_eq!(result.unwrap()["files"].as_array().unwrap().len(), 3);
        } else {
            assert_eq!(result, Err(Error::StaleCollection));
        }
        assert_eq!(images.writes.len(), if change == "before" { 0 } else { 3 });
    }
}

#[test]
fn unclaimed_purchase_cannot_refresh_another_customers_grant() {
    let f = Fixture::scenario("unclaimed");
    let mut db = f.open();
    db.execute_batch(
        "UPDATE commerce_records SET payload=json_set(payload,'$.customerId','another')
         WHERE kind='entitlement' AND id='waiting-gallery'",
    )
    .unwrap();
    let mut source = Source {
        prepared: &f.expected["prepared"],
        calls: 0,
        race: None,
        eligible: false,
    };
    let waiting = |db: &Connection| {
        records(db)
            .into_iter()
            .filter(|r| r[1]["id"] == "waiting" || r[1]["purchaseId"] == "waiting")
            .collect::<Vec<_>>()
    };
    let before = waiting(&db);
    assert_eq!(before.len(), 2);
    access_with_refresh(&mut db, "tenant", "member", now, &mut source).unwrap();
    assert_eq!(waiting(&db), before);
    assert!(
        records(&db)
            .iter()
            .any(|r| r[1]["action"] == "operations.collection_content_refresh_failed")
    );
}
