use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use ubeeq_creator_intake::{
    Admission, Error, Host, Intent, NewCreator, Prepared, Transaction, create,
};

const NOW: &str = "2026-01-01T00:00:00.000Z";
const FINGERPRINT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
fn intent() -> Intent<'static> {
    Intent {
        instance_id: "instance",
        cell_id: "cell",
        region: "local",
        actor_id: "actor",
        handle: "creator",
        display_name: "Creator",
        idempotency_key: Some("unique_01-AB"),
        request_fingerprint: Some(FINGERPRINT),
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Database {
    people: BTreeMap<String, Value>,
    host: BTreeMap<String, Value>,
    generation: usize,
}

#[derive(Default)]
struct Fixture {
    db: RefCell<Database>,
    fail: Cell<&'static str>,
    prepares: Cell<usize>,
    writes: Cell<usize>,
    begins: Cell<usize>,
    competitor: RefCell<Option<Database>>,
}

struct Tx<'a> {
    fixture: &'a Fixture,
    copy: Database,
    dirty: bool,
}

impl Host for Fixture {
    type Error = &'static str;
    type Evidence = usize;
    type Tx<'a> = Tx<'a>;

    async fn begin(&self, _: &Admission<'_>) -> Result<Tx<'_>, Self::Error> {
        self.begins.set(self.begins.get() + 1);
        if self.fail.get() == "denied" {
            return Err("denied");
        }
        Ok(Tx {
            fixture: self,
            copy: self.db.borrow().clone(),
            dirty: false,
        })
    }
    async fn prepare(&self, request: &Admission<'_>) -> Result<Prepared<usize>, Self::Error> {
        self.prepares.set(self.prepares.get() + 1);
        let generation = self.db.borrow().generation;
        if let Some(other) = self.competitor.take() {
            self.db.replace(other);
        }
        if self.fail.get() == "prepare" {
            return Err("prepare");
        }
        let p = &request.intent;
        let mut record = json!({"id":request.creator_id(),"instanceId":p.instance_id,"homeCellId":p.cell_id,"dataHomeRegion":p.region,
            "dataHomeAssignedAt":NOW,"routingRevision":1,"subjectId":p.actor_id,"handle":p.handle,"displayName":p.display_name,"bio":"Original"});
        if self.fail.get() == "bad-intent" {
            record["subjectId"] = json!("other");
        }
        Ok(Prepared {
            record,
            evidence: generation,
        })
    }
}

impl Transaction for Tx<'_> {
    type Error = &'static str;
    type Evidence = usize;
    async fn creator(&mut self, id: &str) -> Result<Option<Value>, Self::Error> {
        Ok(self.copy.people.get(id).cloned())
    }
    async fn host_record(&mut self, id: &str) -> Result<Option<Value>, Self::Error> {
        Ok(self.copy.host.get(id).cloned())
    }
    async fn insert_creator(
        &mut self,
        creator: NewCreator<'_>,
        evidence: usize,
    ) -> Result<Value, Self::Error> {
        let record = creator.record();
        if evidence != self.copy.generation {
            return Err("stale preparation");
        }
        self.fixture.writes.set(self.fixture.writes.get() + 1);
        self.dirty = true;
        let id = record["id"].as_str().unwrap().to_string();
        let mut row = record.clone();
        // The storage adapter reserves the first handle when creating a row.
        row["handleHistory"] = json!([record["handle"]]);
        row["revision"] = json!(1);
        row["createdAt"] = json!(NOW);
        row["updatedAt"] = json!(NOW);
        match self.fixture.fail.get() {
            "unpersisted" => return Ok(row),
            "wrong-revision" => row["revision"] = json!(2),
            "altered" => row["bio"] = json!("unauthorized"),
            "lifecycle" => return Err("lifecycle"),
            _ => (),
        }
        if self.copy.people.insert(id, row.clone()).is_some() {
            return Err("occupied");
        }
        if self.fixture.fail.get() == "forged" {
            row["displayName"] = json!("forged reply");
        }
        Ok(row)
    }
    async fn insert_host_record(&mut self, mut record: Value) -> Result<(), Self::Error> {
        let id = record["id"].as_str().unwrap().to_string();
        if record["namespace"] == self.fixture.fail.get() {
            return Err("host insert");
        }
        match (self.fixture.fail.get(), record["namespace"].as_str()) {
            ("missing-directory", Some("runtime-collection-directory")) => return Ok(()),
            ("wrong-receipt", Some("runtime-creator-intake")) => {
                record["value"]["actorId"] = json!("other")
            }
            _ => {}
        }
        if self.copy.host.insert(id, record).is_some() {
            return Err("occupied");
        }
        Ok(())
    }
    async fn finish(mut self) -> Result<(), Self::Error> {
        if self.copy.generation != self.fixture.db.borrow().generation {
            return Err("condition failed");
        }
        if self.dirty {
            if self.fixture.fail.get() == "commit" {
                return Err("commit");
            }
            self.copy.generation += 1;
            self.fixture.db.replace(self.copy);
            if self.fixture.fail.get() == "lost" {
                return Err("outcome unknown");
            }
        }
        Ok(())
    }
}

#[tokio::test]
async fn two_recovery_points_avoid_recreating_or_restoring_an_edited_creator() {
    let f = Fixture::default();
    f.fail.set("lost");
    let row = create(&f, intent()).await.unwrap();
    let id = row["id"].as_str().unwrap();
    assert_eq!(f.db.borrow().host.len(), 2);
    assert_eq!(f.writes.get(), 1);
    let mut edited = row.clone();
    edited["revision"] = json!(2);
    edited["displayName"] = json!("Retain this name");
    f.db.borrow_mut().people.insert(id.into(), edited.clone());
    f.fail.set("prepare");
    assert_eq!(create(&f, intent()).await.unwrap(), edited);
    assert_eq!(f.prepares.get(), 1);
    for fail in ["", "prepare"] {
        let racing = Fixture::default();
        racing.competitor.replace(Some(f.db.borrow().clone()));
        racing.fail.set(fail);
        assert_eq!(create(&racing, intent()).await.unwrap(), edited);
        assert_eq!(racing.prepares.get(), 1);
        assert_eq!(racing.writes.get(), 0);
    }
    f.fail.set("denied");
    assert_eq!(create(&f, intent()).await, Err(Error::Host("denied")));
}

#[tokio::test]
async fn storage_must_return_and_persist_exactly_the_intended_creator() {
    for fault in [
        "missing-directory",
        "wrong-receipt",
        "bad-intent",
        "unpersisted",
        "wrong-revision",
        "forged",
        "altered",
        "lifecycle",
        "prepare",
        "runtime-collection-directory",
        "runtime-creator-intake",
        "commit",
    ] {
        let f = Fixture::default();
        f.fail.set(fault);
        let error = create(&f, intent()).await.unwrap_err();
        if matches!(
            fault,
            "missing-directory"
                | "wrong-receipt"
                | "bad-intent"
                | "unpersisted"
                | "wrong-revision"
                | "forged"
                | "altered"
        ) {
            assert_eq!(error, Error::InvalidCreation, "{fault}");
        } else {
            assert!(matches!(error, Error::Host(_)), "{fault}");
        }
        assert_eq!(*f.db.borrow(), Database::default(), "{fault}");
        f.fail.set("");
        create(&f, intent()).await.unwrap();
    }
}

#[tokio::test]
async fn never_turn_new_edits_or_transfers_into_a_new_intent() {
    let f = Fixture::default();
    let row = create(&f, intent()).await.unwrap();
    for changed in [
        Intent {
            handle: "other",
            ..intent()
        },
        Intent {
            display_name: "Other",
            ..intent()
        },
        Intent {
            request_fingerprint: None,
            ..intent()
        },
    ] {
        assert_eq!(create(&f, changed).await, Err(Error::Conflict));
    }
    for changed in [
        Intent {
            region: "elsewhere",
            ..intent()
        },
        Intent {
            cell_id: "elsewhere",
            ..intent()
        },
    ] {
        assert_eq!(create(&f, changed).await, Err(Error::Reconcile));
    }
    let saved = f.db.borrow().clone();
    for field in [
        "instanceId",
        "subjectId",
        "homeCellId",
        "dataHomeRegion",
        "id",
    ] {
        f.db.borrow_mut().people.values_mut().next().unwrap()[field] = json!("other");
        assert_eq!(create(&f, intent()).await, Err(Error::Reconcile));
        f.db.replace(saved.clone());
    }
    for field in [
        "scopeId",
        "key",
        "id",
        "namespace",
        "homeCellId",
        "instanceId",
        "dataHomeRegion",
    ] {
        let mut data = saved.clone();
        data.host
            .values_mut()
            .find(|v| v["namespace"] == "runtime-creator-intake")
            .unwrap()[field] = json!("other");
        f.db.replace(data);
        assert_eq!(create(&f, intent()).await, Err(Error::Reconcile));
    }
    f.db.replace(saved.clone());
    f.db.borrow_mut().people.clear();
    assert_eq!(create(&f, intent()).await, Err(Error::Reconcile));
    f.db.replace(saved);
    f.db.borrow_mut().host.clear();
    assert_eq!(create(&f, intent()).await, Err(Error::Occupied));
    assert_eq!(f.writes.get(), 1);
    for other in [
        Intent {
            actor_id: "another",
            ..intent()
        },
        Intent {
            instance_id: "another",
            ..intent()
        },
        Intent {
            idempotency_key: None,
            ..intent()
        },
        Intent {
            idempotency_key: None,
            ..intent()
        },
    ] {
        let second = create(&f, other).await.unwrap();
        assert_ne!(row["id"], second["id"]);
    }
    assert_eq!(f.db.borrow().people.len(), 5);
}

#[tokio::test]
async fn invalid_intents_are_rejected_before_any_host_access() {
    let f = Fixture::default();
    for key in ["", "request id", "bad/unsafe", "\n", "é", &"x".repeat(129)] {
        assert_eq!(
            create(
                &f,
                Intent {
                    idempotency_key: Some(key),
                    ..intent()
                }
            )
            .await,
            Err(Error::InvalidKey)
        );
    }
    for digest in ["", "not a digest", &"A".repeat(64), &"0".repeat(65)] {
        assert_eq!(
            create(
                &f,
                Intent {
                    request_fingerprint: Some(digest),
                    ..intent()
                }
            )
            .await,
            Err(Error::InvalidFingerprint)
        );
    }
    assert_eq!(f.begins.get(), 0);
    assert_eq!(f.prepares.get(), 0);
}

#[tokio::test]
#[ignore = "run with scripts/verify-creator-intake-rust-parity.mjs"]
async fn compare_runtime_intake() {
    let path = std::env::var("CREATOR_INTAKE_CASES").unwrap();
    let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(!cases.is_empty());
    let f = Fixture::default();
    for (index, case) in cases.iter().enumerate() {
        if let Some(edit) = case.get("edit") {
            let mut db = f.db.borrow_mut();
            let row = db.people.get_mut(edit["id"].as_str().unwrap()).unwrap();
            assert_eq!(row["revision"], edit["revision"]);
            row.as_object_mut()
                .unwrap()
                .extend(edit["patch"].as_object().unwrap().clone());
            row["revision"] = json!(edit["revision"].as_u64().unwrap() + 1);
            db.generation += 1;
        }
        let input = &case["input"];
        let required = |key: &str| input[key].as_str().unwrap();
        let request = Intent {
            instance_id: required("instanceId"),
            cell_id: required("cellId"),
            region: required("region"),
            actor_id: required("actorId"),
            handle: required("handle"),
            display_name: required("displayName"),
            idempotency_key: Some(required("idempotencyKey")),
            request_fingerprint: input["requestFingerprint"].as_str(),
        };
        let result = match create(&f, request).await {
            Ok(row) => json!({"creator":row}),
            Err(error) => {
                let (status, code, message) = error.contract().expect("unexpected host failure");
                json!({"status":status,"code":code,"message":message})
            }
        };
        assert_eq!(result, case["result"], "result {index}");
        assert_eq!(
            json!(f.prepares.get()),
            case["prepares"],
            "preparation {index}"
        );
        assert_eq!(
            json!(f.db.borrow().people),
            case["people"],
            "Creators {index}"
        );
        assert_eq!(
            json!(f.db.borrow().host),
            case["host"],
            "runtime records {index}"
        );
    }
}
