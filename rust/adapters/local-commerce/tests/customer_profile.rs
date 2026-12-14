use rusqlite::Connection;
use time::OffsetDateTime;
use ubeeq_commerce::member::{
    Config,
    session::{
        customer_profile::{Operation, Response},
        recovery::Actor,
    },
};
#[test]
fn scoped_erasure_keeps_other_deployments_and_customer_uniqueness() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE commerce_records(deployment TEXT,kind TEXT,id TEXT,owner TEXT,environment TEXT,payload TEXT,PRIMARY KEY(deployment,kind,id));
        CREATE TABLE commerce_uniques(deployment TEXT,kind TEXT,key TEXT,record_id TEXT,PRIMARY KEY(deployment,kind,key));").unwrap();
    let run = |db: &mut Connection, op| {
        ubeeq_local_commerce::customer_profile(
            db,
            "tenant",
            &"x".repeat(32),
            &Config::default(),
            Actor::Standard {
                user: "actor",
                subject: "actor",
            },
            op,
            OffsetDateTime::now_utc,
        )
        .unwrap()
    };
    let Response::Body(profile) = run(&mut db, Operation::Read) else {
        panic!()
    };
    for deployment in ["tenant", "other"] {
        let row = serde_json::json!({"id":"old","deploymentId":deployment,"environment":"live","ownerId":profile["id"],"customerId":profile["id"]});
        db.execute(
            "INSERT INTO commerce_records VALUES(?,'session','old',?,'live',?)",
            rusqlite::params![deployment, profile["id"].as_str().unwrap(), row.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO commerce_uniques VALUES(?,'session','key','old')",
            [deployment],
        )
        .unwrap();
    }
    assert_eq!(
        run(&mut db, Operation::Erase),
        Response::Body(serde_json::json!({"erased":true}))
    );
    for table in ["commerce_records", "commerce_uniques"] {
        let owner: String = db
            .query_row(
                &format!("SELECT deployment FROM {table} WHERE kind='session'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(owner, "other");
    }
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM commerce_uniques WHERE kind='customer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}
