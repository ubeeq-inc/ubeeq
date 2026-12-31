use super::*;
use serde_json::{Value, json};

fn request() -> Discovery {
    Discovery {
        tenant_id: "tenant".into(),
        cell_id: "west".into(),
        creator_id: "creator".into(),
        actor_id: "member".into(),
        provider: Provider::Discord,
        connection_id: "connection".into(),
        authorization_revision: "revision".into(),
    }
}

fn source() -> Value {
    json!({
        "kind":"forum", "creatorId":"creator", "id":"guild:channel", "provider":"discord",
        "connectionId":"connection", "label":"Archive", "containers":[
            {"kind":"guild","id":"guild"}, {"kind":"channel","id":"channel"}
        ], "authors":[{"id":"author","label":"Author","provenanceOnly":true}], "revision":"rev"
    })
}

fn verify(requested: Discovery, rows: Vec<Value>) -> Result<VerifiedSources, Invalid> {
    request().verify(Sources {
        request: requested,
        items: rows
            .into_iter()
            .map(|row| serde_json::from_value(row).unwrap())
            .collect(),
    })
}

#[test]
fn scoped_source_response_only_exposes_original_fields() {
    let current = verify(request(), vec![source()]).unwrap();
    assert_eq!(current.items().len(), 1);
    assert!(current.get("guild:channel").is_some());
    assert!(current.get("other").is_none());
    assert_eq!(
        serde_json::to_value(current).unwrap(),
        json!({"items":[source()]})
    );
    assert!(verify(request(), vec![]).unwrap().items().is_empty());
    for p in [Provider::Tumblr, Provider::Discord, Provider::DeviantArt] {
        assert_eq!(json!(p), p.as_str());
    }
}

#[test]
fn every_request_dimension_is_required_again_on_response() {
    for change in [
        Discovery {
            tenant_id: "tenant-2".into(),
            ..request()
        },
        Discovery {
            cell_id: "east".into(),
            ..request()
        },
        Discovery {
            creator_id: "creator-2".into(),
            ..request()
        },
        Discovery {
            actor_id: "another".into(),
            ..request()
        },
        Discovery {
            provider: Provider::Tumblr,
            ..request()
        },
        Discovery {
            connection_id: "connection-2".into(),
            ..request()
        },
        Discovery {
            authorization_revision: "changed".into(),
            ..request()
        },
    ] {
        assert!(verify(change, vec![source()]).is_err());
    }
    assert!(
        Discovery {
            actor_id: " ".into(),
            ..request()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn reject_ambiguous_or_unbound_sources_without_partial_results() {
    assert!(verify(request(), vec![source(), source()]).is_err());
    for (key, bad) in [
        ("provider", json!("tumblr")),
        ("creatorId", json!("neighbor")),
        ("connectionId", json!("other")),
        ("revision", json!("\u{feff}")),
        ("containers", json!([])),
        ("authors", json!([])),
        (
            "authors",
            json!([{"id":"same","label":"A"},{"id":"same","label":"B"}]),
        ),
        ("label", json!("a".repeat(8193))),
    ] {
        let mut second = source();
        second["id"] = json!("second");
        second[key] = bad;
        assert!(verify(request(), vec![source(), second]).is_err(), "{key}");
    }
    for name in ["credential", "secretReference", "privateUrl"] {
        let mut row = source();
        row[name] = json!("forbidden");
        assert!(serde_json::from_value::<Source>(row).is_err());
    }
}

fn wire_scope() -> Value {
    json!({
        "from":"2026-01-01T00:00:00Z","to":"2026-01-02T00:00:00Z",
        "sourceIds":["source"],"authorIds":["author"],"includeAttachments":false,
        "includeAttributedMaterial":false,"includeMetadataOnly":false,
        "limits":{"pages":1,"candidates":1,"elapsedMilliseconds":100}
    })
}

#[test]
fn only_explicitly_selected_material_in_the_half_open_window_qualifies() {
    let mut row = wire_scope();
    let scope = Scope::validate(&row, &Utc).unwrap();
    let at = scope.window().start;
    let test = |kind, author_id, posted_ms, completeness| {
        scope.excludes(Candidate {
            author_id,
            kind,
            posted_ms,
            completeness,
        })
    };
    use Exclusion::*;
    assert_eq!(test("original", "author", Some(at), "complete"), None);
    assert_eq!(
        test("original", "author", Some(scope.window().end), "complete"),
        Some(OutsideDateScope)
    );
    assert_eq!(
        test("original", "author", None, "complete"),
        Some(OutsideDateScope)
    );
    assert_eq!(
        test("system", "other", None, "unavailable"),
        Some(SystemMessage)
    );
    assert_eq!(
        test("reply", "author", Some(at), "complete"),
        Some(AuthorExcluded)
    );
    assert_eq!(
        test("repost", "author", Some(at), "complete"),
        Some(AuthorExcluded)
    );
    assert_eq!(
        test("original", "other", Some(at), "complete"),
        Some(AuthorExcluded)
    );
    assert_eq!(
        test("original", "author", Some(at), "metadata_only"),
        Some(MetadataSelectionRequired)
    );
    assert_eq!(
        test("original", "author", Some(at), "unavailable"),
        Some(SourceUnavailable)
    );
    row["includeMetadataOnly"] = json!(true);
    row["includeReplies"] = json!(true);
    let scope = Scope::validate(&row, &Utc).unwrap();
    assert_eq!(
        scope.excludes(Candidate {
            author_id: "author",
            kind: "reply",
            posted_ms: None,
            completeness: "metadata_only"
        }),
        None
    );
}

#[test]
fn reject_invalid_retained_records_even_on_a_matching_selection() {
    let mut binding = json!({
        "id":"id","tenantId":"t","ownerId":"o","requestedByUserId":"a","connectionId":"c",
        "authorizationRevision":"r","scope":wire_scope(),"candidateSourceKeys":["first"],
        "expiresAt":"2026-03-01T00:00:00Z"
    });
    let keys = json!(["first"]);
    let expected = || ExpectedPreview {
        tenant_id: "t",
        owner_id: "o",
        requested_by_user_id: "a",
        connection_id: "c",
        authorization_revision: "r",
        selected_source_keys: &keys,
        now_ms: 1,
    };
    assert!(require_preview(&binding, expected(), &Utc).is_ok());
    binding["candidateSourceKeys"] = json!(["first", {}]);
    assert!(require_preview(&binding, expected(), &Utc).is_err());
    binding["candidateSourceKeys"] = keys.clone();
    binding["scope"]["from"] = json!(123);
    assert!(require_preview(&binding, expected(), &Utc).is_err());
}
