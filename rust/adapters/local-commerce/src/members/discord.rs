use super::*;
use time::Duration;
use ubeeq_commerce::discord::*;
#[derive(Default)]
struct Mock {
    member: Option<bool>,
    fail: bool,
    locks: Vec<String>,
    writes: Vec<Value>,
    db: Option<Connection>,
}
impl Provider for Mock {
    type Guard<'a> = &'a mut Self;
    fn lock(&mut self, owner: &str) -> Result<Self::Guard<'_>> {
        self.locks.push(owner.into());
        Ok(self)
    }
}
impl Locked for &mut Mock {
    fn member(&mut self, _: &Target) -> Reply<Option<bool>> {
        Ok(self.member)
    }
    fn validate_and_set(&mut self, t: &Target, present: bool) -> Reply<()> {
        self.writes.push(json!(t.guild_user_role()));
        self.member = Some(present);
        if let Some(mut db) = self.db.take() {
            atomic(&mut db, "tenant", |tx| {
                let mut g = tx.get("entitlement", "grant")?.unwrap();
                g["state"] = json!("revoked");
                tx.update("entitlement", &g)
            })
            .unwrap();
        }
        if self.fail {
            Err((Failure::Conflict, 120))
        } else {
            Ok(())
        }
    }
}
fn fixture(
    run: impl FnOnce(&mut Store<'_>, Value, OffsetDateTime, &std::path::Path) -> Result<()>,
) {
    let dir = std::env::temp_dir().join(format!(
        "roles-{}-{:?}-{}",
        std::process::id(),
        std::thread::current().id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let mut expected = Value::Null;
    for name in ["node.sqlite", "test.sqlite"] {
        let mut command = std::process::Command::new("node");
        command.arg("tests/discord.mjs").arg(dir.join(name));
        if name == "node.sqlite" {
            command.arg("execute");
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        if name == "node.sqlite" {
            expected = serde_json::from_slice(&out.stdout).unwrap();
        }
    }
    let mut db = Connection::open(&file).unwrap();
    let mut repo = Store {
        db: &mut db,
        deployment: "tenant",
        cipher: Cipher::new(&"x".repeat(32)).unwrap(),
    };
    let at = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    repo.transaction(|tx| {
        assert_eq!(schedule(tx, at, 10)?, 1);
        assert_eq!(schedule(tx, at, 10)?, 0);
        Ok(())
    })
    .unwrap();
    run(&mut repo, expected, at, &file).unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn discord_node_parity_and_membership() {
    fixture(|repo, expected, at, _| {
        let mut p = Mock::default();
        assert_eq!(repo.transaction(|tx| tx.list("job"))?[0], expected["job"]);
        assert_eq!(
            run_next(repo, &mut p, "worker", || at)?,
            Some((
                expected["job"]["id"].as_str().unwrap().to_owned(),
                Outcome::Retry(Failure::Membership)
            ))
        );
        repo.transaction(|tx| {
            assert_eq!(tx.list("job")?.len(), 1);
            assert_eq!(tx.list("discordRole")?[0]["status"], "needs_membership");
            Ok(())
        })?;
        p.member = Some(false);
        p.locks.clear();
        assert_eq!(
            tick(repo, &mut p, "worker", || at + Duration::seconds(3))?,
            Outcome::Delivered
        );
        assert_eq!(json!(p.locks), expected["locks"]);
        assert_eq!(json!(p.writes), expected["writes"]);
        assert_eq!(
            repo.transaction(|tx| tx.list("discordRole"))?[0],
            expected["role"]
        );
        Ok(())
    })
}
#[test]
fn discord_revoked_while_adding() {
    fixture(|repo, _, at, file| {
        let mut p = Mock {
            member: Some(false),
            db: Some(Connection::open(file).unwrap()),
            ..Default::default()
        };
        assert_eq!(tick(repo, &mut p, "worker", || at)?, Outcome::Delivered);
        assert_eq!(p.member, Some(true));
        assert_eq!(tick(repo, &mut p, "worker", || at)?, Outcome::Delivered);
        assert_eq!(p.member, Some(false));
        assert_eq!(tick(repo, &mut p, "worker", || at)?, Outcome::Idle);
        Ok(())
    })
}

#[test]
fn discord_unknown_write_is_observed_before_retry() {
    fixture(|repo, _, at, _| {
        let mut p = Mock {
            member: Some(false),
            fail: true,
            ..Default::default()
        };
        assert_eq!(
            tick(repo, &mut p, "worker", || at)?,
            Outcome::Retry(Failure::Conflict)
        );
        repo.transaction(|tx| {
            assert_eq!(tx.list("audit")?[0]["action"], "discord.conflict");
            assert_eq!(tx.list("discordRole")?[0]["status"], "conflict");
            assert_eq!(
                tx.list("job")?
                    .iter()
                    .filter(|j| j["kind"] == "creator_notice")
                    .count(),
                1
            );
            Ok(())
        })?;
        assert_eq!(
            tick(repo, &mut p, "worker", || at + Duration::seconds(119))?,
            Outcome::Idle
        );
        assert_eq!(
            tick(repo, &mut p, "worker", || at + Duration::seconds(120))?,
            Outcome::Delivered
        );
        assert_eq!(p.writes.len(), 1);
        Ok(())
    })
}

#[test]
fn discord_preserves_preexisting_and_shared_roles() {
    for preexisting in [false, true] {
        fixture(|repo, _, at, _| {
            let mut p = Mock {
                member: Some(preexisting),
                ..Default::default()
            };
            assert_eq!(tick(repo, &mut p, "worker", || at)?, Outcome::Delivered);
            repo.transaction(|tx| {
                let mut grant = tx.get("entitlement", "grant")?.unwrap();
                if !preexisting {
                    let mut other = grant.clone();
                    other["id"] = json!("other-grant");
                    other["ownerId"] = json!("other-creator");
                    tx.insert("entitlement", &other, None)?;
                }
                grant["endsAt"] = json!("2024-01-31T12:34:57.000Z");
                tx.update("entitlement", &grant)?;
                assert_eq!(
                    schedule(tx, at + Duration::seconds(1), 10)?,
                    if preexisting { 1 } else { 2 }
                );
                assert_eq!(tx.get("entitlement", "grant")?.unwrap()["state"], "revoked");
                Ok(())
            })?;
            p.writes.clear();
            for _ in 0..if preexisting { 1 } else { 2 } {
                assert_eq!(
                    tick(repo, &mut p, "worker", || at + Duration::seconds(2))?,
                    Outcome::Delivered
                );
            }
            assert_eq!(
                tick(repo, &mut p, "worker", || at + Duration::seconds(2))?,
                Outcome::Idle
            );
            assert!(p.writes.is_empty());
            assert_eq!(p.member, Some(true));
            Ok(())
        })
    }
}

#[test]
fn discord_erasure_releases_managed_role_after_confirmation() {
    fixture(|repo, _, at, _| {
        let mut p = Mock {
            member: Some(false),
            ..Default::default()
        };
        assert_eq!(tick(repo, &mut p, "worker", || at)?, Outcome::Delivered);
        let later = at + Duration::minutes(15);
        repo.transaction(|tx| {
            let mut customer = tx.get("customer", "buyer")?.unwrap();
            customer["erasedAt"] = json!("2024-01-31T12:40:00.000Z");
            customer.as_object_mut().unwrap().remove("discordUserId");
            tx.update("customer", &customer)?;
            assert_eq!(schedule(tx, later, 10)?, 1);
            Ok(())
        })?;
        assert_eq!(tick(repo, &mut p, "worker", || later)?, Outcome::Delivered);
        assert_eq!(p.member, Some(false));
        assert!(repo.transaction(|tx| tx.list("discordRole"))?.is_empty());
        Ok(())
    })
}

#[test]
fn discord_oauth_binds_customer_creator_and_environment() {
    use ubeeq_commerce::member::session::{
        discord::{Guild, Session, Setup, Source},
        recovery::Actor,
    };
    fixture(|repo, _, at, file| {
        let config = Config::default();
        let actor = |user| Actor::Standard {
            user,
            subject: user,
        };
        let me = Session {
            actor: &actor("alice"),
            config: &config,
        };
        let other = Session {
            actor: &actor("bob"),
            config: &config,
        };
        let sign = |_: &[u8]| "proof".to_string();
        let state = repo.transaction(|tx| me.begin(tx, None, "live", at, sign))?;
        for bad in [
            state.replace("proof", "wrong"),
            format!("{state}."),
            format!("{state}.suffix"),
        ] {
            assert!(matches!(
                repo.transaction(|tx| me.inspect(tx, &bad, at)),
                Err(Error::InvalidCredentials)
            ));
        }
        assert!(matches!(
            repo.transaction(|tx| other.inspect(tx, &state, at)),
            Err(Error::InvalidCredentials)
        ));
        assert!(matches!(
            repo.transaction(|tx| me.inspect(tx, &state, at + Duration::minutes(10))),
            Err(Error::InvalidCredentials)
        ));
        let preview = repo.transaction(|tx| me.inspect(tx, &state, at))?;
        assert_eq!(preview.creator(), None);
        let consumed = repo.transaction(|tx| me.consume(tx, &state, &preview, at))?;
        assert!(matches!(
            repo.transaction(|tx| me.consume(tx, &state, &preview, at)),
            Err(Error::InvalidCredentials)
        ));
        repo.transaction(|tx| me.link(tx, consumed, "777", at))?;
        assert!(
            repo.transaction(|tx| tx.list("customer"))?
                .iter()
                .any(|c| c["subjectId"] == "alice" && c["discordUserId"] == "777")
        );
        let guild = Guild::parse(
            &json!({"guildId":"10","roleIds":["20"],"inviteUrl":"https://discord.gg/test"}),
        )
        .unwrap();
        for url in [
            "https://discord.gg.evil.test/a",
            "https://discord.gg/a?b",
            "https://actor@discord.gg/a",
            "http://discord.gg/a",
            "https://discord.com/not-invite/a",
        ] {
            assert!(
                Guild::parse(&json!({"guildId":"10","roleIds":["20"],"inviteUrl":url})).is_err()
            );
        }
        for environment in ["sandbox", "live"] {
            let state =
                repo.transaction(|tx| me.begin(tx, Some("writer"), environment, at, sign))?;
            let preview = repo.transaction(|tx| me.inspect(tx, &state, at))?;
            assert_eq!(preview.creator(), Some("writer"));
            let consumed = repo.transaction(|tx| me.consume(tx, &state, &preview, at))?;
            let id = repo.transaction(|tx| me.start_setup(tx, consumed, "tenant/ref", at))?;
            assert!(matches!(
                repo.transaction(|tx| me.setup(tx, "other", &id, at)),
                Err(Error::InvalidCredentials)
            ));
            assert!(matches!(
                repo.transaction(|tx| other.setup(tx, "writer", &id, at)),
                Err(Error::InvalidCredentials)
            ));
            let setup = repo.transaction(|tx| me.setup(tx, "writer", &id, at))?;
            assert_eq!(setup.reference(), "tenant/ref");
            let result = std::process::Command::new("node")
                .arg("tests/discord-setup.mjs")
                .arg(file)
                .arg(&id)
                .arg(&state)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let saved = repo.transaction(|tx| {
                me.configure(
                    tx,
                    Source::Setup(&setup),
                    &guild,
                    &[json!({"id":"20","name":"Reader"})],
                    at,
                )
            })?;
            assert_eq!(saved, environment == "sandbox");
            if saved {
                assert!(
                    repo.transaction(|tx| me.setup(tx, "writer", &id, at))
                        .is_err()
                );
            }
            let later = if saved {
                at
            } else {
                at + Duration::minutes(10)
            };
            let pending = repo.transaction(|tx| Setup::cleanup(tx, later))?;
            assert_eq!(pending.len(), 1);
            repo.transaction(|tx| pending[0].removed(tx, later))?;
        }
        assert_eq!(
            repo.transaction(|tx| tx.list("guild"))?[0]["roleLabels"]["20"],
            "Reader"
        );
        assert_eq!(repo.transaction(|tx| tx.list("audit"))?.len(), 1);
        Ok(())
    })
}
