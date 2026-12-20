use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use ubeeq_compatible_host::{Error, Exposure, Host, Position, Settings};

fn settings() -> Settings<'static> {
    Settings {
        instance_id: Some("instance"),
        origin: Some("https://HOST.example:443"),
        authorization_endpoint: Some("https://login.example/authorize?flow=code"),
    }
}

fn configured() -> Host {
    Host::configure("service", settings(), Exposure::PublicHttps)
        .unwrap()
        .unwrap()
}

#[test]
fn configure_explicit_origins_or_remain_disabled() {
    assert!(
        Host::configure("service", Settings::default(), Exposure::PublicHttps)
            .unwrap()
            .is_none()
    );
    let partial = Settings {
        instance_id: Some("one"),
        ..Settings::default()
    };
    assert!(matches!(
        Host::configure("service", partial, Exposure::PublicHttps),
        Err(Error::Configuration)
    ));
    assert_eq!(
        configured().discovery(),
        &json!({
            "instanceId":"instance","service":"service","canonicalOrigin":"https://host.example",
            "authorizationEndpoint":"https://login.example/authorize?flow=code","apiBaseUrl":"https://host.example/ubeeq/v1/",
            "protocolVersions":["1.0"],"capabilities":["inventory.read"],
            "extensions":{"authentication":"existing-session-bearer","inventory":"work-metadata-v1"}
        })
    );
    for field in [
        "wrong name",
        "a\u{0000}",
        &"x".repeat(201),
        &"🙂".repeat(101),
    ] {
        let bad = Settings {
            instance_id: Some(field),
            ..settings()
        };
        assert!(Host::configure("service", bad, Exposure::PublicHttps).is_err());
        assert!(Host::configure(field, settings(), Exposure::PublicHttps).is_err());
    }
    for origin in [
        "https://user:pass@host.example",
        "https://host.example/a",
        "https://host.example?x=1",
        "//relative",
        "https://host.example#ignored",
    ] {
        assert!(
            Host::configure(
                "service",
                Settings {
                    origin: Some(origin),
                    ..settings()
                },
                Exposure::LocalDevelopment
            )
            .is_err()
        );
    }
}

#[test]
fn both_endpoints_are_subject_to_public_address_constraints() {
    for local in [
        "http://example.test",
        "https://127.1",
        "https://10.1.2.3",
        "https://169.254.169.254",
        "https://172.31.0.1",
        "https://192.168.1.1",
        "https://100.127.255.255",
        "https://LOCALHOST.",
        "https://a.localhost",
        "https://node.local",
        "https://node",
        "https://[::1]",
        "https://[::ffff:127.0.0.1]",
        "https://[2002::]",
        "https://[2001:db8::1]",
        "https://[3fff:fff::]",
    ] {
        for s in [
            Settings {
                origin: Some(local),
                ..settings()
            },
            Settings {
                authorization_endpoint: Some(local),
                ..settings()
            },
        ] {
            assert!(
                Host::configure("service", s, Exposure::PublicHttps).is_err(),
                "{local}"
            );
            assert!(
                Host::configure("service", s, Exposure::LocalDevelopment)
                    .unwrap()
                    .is_some()
            );
        }
    }
}

fn work() -> Value {
    json!({"workId":"a#b","tenantId":"tenant","creatorId":"space","revision":7,"title":"Test","status":"draft","kind":"article",
    "updatedAt":"2026-10-02T12:12:12.000Z","extra":{"sourceKey":"hidden"},"draft":"hidden","storageKey":"hidden"})
}

#[test]
fn disclose_only_selected_metadata_in_scope() {
    let host = configured();
    let target = host.target("tenant", "actor", "space").unwrap();
    assert_eq!(
        target.capabilities(),
        json!({"instanceId":"instance","remoteAccountId":"actor","remoteSpaceId":"space","capabilities":["inventory.read"]})
    );
    let mut rows = vec![work()];
    for (field, v) in [
        ("tenantId", "other"),
        ("creatorId", "other"),
        ("status", "deleted"),
    ] {
        let mut row = work();
        row[field] = json!(v);
        rows.push(row);
    }
    assert!(
        target
            .request(Some("1"), None)
            .unwrap()
            .project(&rows, None)
            .is_err()
    );
    let page = target.request(None, None).unwrap();
    assert_eq!(page.limit(), 50);
    assert_eq!(
        page.project(&rows, None).unwrap(),
        json!({
          "instanceId":"instance","remoteAccountId":"actor","remoteSpaceId":"space",
          "items":[{"workId":"a#b","revision":"7","title":"Test","kind":"article","status":"draft","updatedAt":"2026-10-02T12:12:12.000Z"}]
        })
    );
    for (field, value) in [
        ("revision", json!(-1)),
        ("revision", json!(9007199254740992u64)),
        ("title", json!({"nested":"hidden"})),
        ("kind", Value::Null),
    ] {
        let mut invalid = work();
        invalid[field] = value;
        assert_eq!(page.project(&[invalid], None), Err(Error::InvalidRecord));
    }
}

#[test]
fn cursor_is_bound_to_the_current_target_and_progresses_on_deleted_rows() {
    let host = configured();
    let target = host.target("tenant", "actor", "space").unwrap();
    let mut deleted = work();
    deleted["status"] = json!("deleted");
    let last = Position::new("a#b", "2026-10-02T12:12:12.000Z").unwrap();
    let first = target
        .request(Some("1"), None)
        .unwrap()
        .project(&[deleted], Some(&last))
        .unwrap();
    assert_eq!(first["items"], json!([]));
    let token = first["nextCursor"].as_str().unwrap();
    let req = target.request(Some("100"), Some(token)).unwrap();
    assert_eq!(req.after().unwrap(), &last);
    assert_eq!(
        req.after().unwrap().sort_key(),
        "WORK#2026-10-02T12:12:12.000Z#a#b"
    );
    assert_eq!(req.project(&[], Some(&last)), Err(Error::InvalidRecord));
    let other = Host::configure(
        "service",
        Settings {
            instance_id: Some("other"),
            ..settings()
        },
        Exposure::PublicHttps,
    )
    .unwrap()
    .unwrap();
    for foreign in [
        other.target("tenant", "actor", "space"),
        host.target("tenant", "other", "space"),
        host.target("tenant", "actor", "other"),
    ] {
        assert!(foreign.unwrap().request(None, Some(token)).is_err());
    }
    let old=URL_SAFE_NO_PAD.encode(br#"{"v":1,"instanceId":"instance","accountId":"actor","spaceId":"space","after":{"updatedAt":"2026-10-02T12:12:12.000Z","workId":"a#b"}}"#);
    assert_eq!(
        target.request(None, Some(&old)).unwrap().after(),
        Some(&last)
    );
}

#[test]
fn malformed_parameters_never_restart_at_the_first_page() {
    let host = configured();
    for space in ["", &"x".repeat(501), &"🙂".repeat(251)] {
        assert!(host.target("t", "u", space).is_err());
    }
    let target = host.target("t", "u", "space").unwrap();
    for limit in [
        "", "0", "101", "999", "+1", "01", " 1", "1.0", "1e0", "10\n", "1,2",
    ] {
        assert!(target.request(Some(limit), None).is_err());
    }
    for cursor in ["", "e30", "{}", "anNvbg==", "a+", &"A".repeat(4097)] {
        assert!(target.request(None, Some(cursor)).is_err());
    }
    for (id, at) in [
        ("a", "nonsense"),
        ("a", "2024#x"),
        ("a", "2026-10-01\n"),
        ("", "2026-01-02"),
        ("a\n", "2026-01-02"),
    ] {
        assert!(Position::new(id, at).is_err());
    }
}
