use serde_json::{Value, json};
use ubeeq_collection_release::plans::preferences::{defaults, resolve};

fn base() -> Value {
    json!({"creator":{"revision":1,"settings":defaults("Etc/UTC").unwrap()}})
}

#[test]
fn defaults_are_inert_and_their_time_zone_is_checked() {
    let data = base();
    let settings = &data["creator"]["settings"];
    for kind in ["initial", "additions"] {
        assert_eq!(settings[kind]["behaviour"], "off");
        assert_eq!(settings[kind]["timing"]["timeZone"], "Etc/UTC");
        assert_eq!(settings[kind]["destinations"], json!([]));
    }
    assert!(defaults("Not/AZone").is_err());
    assert_eq!(
        resolve(&data).unwrap()["contributingRevisions"],
        json!({"creator":1})
    );
}

#[test]
fn replace_groups_wholesale_preserving_unmodified_fields_and_the_original() {
    let mut layers = base();
    layers["creator"]["settings"]["initial"]["template"]["custom"] = json!("preserved");
    layers["creator"]["settings"]["initial"]["media"]["old"] = json!("obsolete");
    layers["collection"] = json!({"revision":7,"patch":{"initial":{
       "media":{"mode":"none"},"timing":{"mode":"after_publication","timeZone":"America/Winnipeg"}
    }}});
    layers["release"] = json!({"revision":9,"patch":{"initial":{
        "media":null,"timing":{"mode":"after_publication","timeZone":"UTC"}
    },"additions":{"links":{"secondary":[]}}}});
    let snapshot = layers.clone();
    let effective = resolve(&layers).unwrap();
    assert_eq!(layers, snapshot);
    assert_eq!(
        effective["settings"]["initial"]["media"],
        json!({"mode":"none"})
    );
    assert_eq!(
        effective["settings"]["initial"]["template"]["custom"],
        "preserved"
    );
    assert_eq!(effective["inheritance"]["initial"]["media"], "collection");
    assert_eq!(effective["inheritance"]["initial"]["timing"], "release");
    assert_eq!(effective["inheritance"]["initial"]["template"], "creator");
    assert_eq!(effective["inheritance"]["additions"]["links"], "release");
    assert_eq!(
        effective["contributingRevisions"],
        json!({"creator":1,"collection":7,"release":9})
    );
}

#[test]
fn disabled_rules_still_validate_and_unknown_groups_never_copy_patch_contents() {
    let mut layers = base();
    layers["collection"] = json!({"revision":2,"patch":{"additions":{"behaviour":"draft"}}});
    assert_eq!(resolve(&layers).unwrap_err().code, "INVALID_INPUT");
    layers["release"] = json!({"revision":4,"patch":{"additions":{"behaviour":"off"}}});
    assert!(resolve(&layers).is_ok());
    layers["release"]["patch"]["initial"] = json!({"unknown":"hidden"});
    assert_eq!(
        resolve(&layers).unwrap_err().message,
        "Unknown preference group: unknown."
    );
    layers["release"]["patch"]["initial"] = json!({"bad\nkey":null});
    assert_eq!(
        resolve(&layers).unwrap_err().message,
        "Unknown preference group."
    );
}

#[test]
fn validation_fails_closed_on_damaged_scopes() {
    for layer in ["creator", "collection", "release"] {
        for revision in [
            json!(0),
            json!(-1),
            json!(9007199254740992_u64),
            json!(1.5),
            json!("1"),
            Value::Null,
        ] {
            let mut layers = base();
            layers[layer]["revision"] = revision;
            assert_eq!(
                resolve(&layers).unwrap_err().message,
                "Preference revisions must be positive integers."
            );
        }
    }
    for input in [
        Value::Null,
        json!({"creator":{"revision":1,"settings":{}}}),
        json!({"creator":{"revision":1,"settings":[]}}),
    ] {
        assert!(resolve(&input).is_err());
    }
}
