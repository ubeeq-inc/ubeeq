use serde_json::{Value, json};
use ubeeq_collection_metadata::{
    service::{
        catalog::{review::*, *},
        *,
    },
    *,
};

#[derive(Default)]
struct Reads {
    rows: Vec<Value>,
    job: Option<Value>,
    calls: usize,
    failed: bool,
}
impl FreshRead for Reads {
    fn folder(&mut self, a: &Authorized<'_>, id: &str) -> Result<Option<Value>> {
        self.calls += 1;
        assert_eq!(a.id(), "a");
        assert_eq!(a.remote_account(), "user");
        if self.failed {
            return Err(Error::new(
                "unavailable_value",
                "private provider diagnostic",
            ));
        }
        Ok(self
            .rows
            .iter()
            .find(|g| g["externalCollectionId"] == id)
            .cloned())
    }
}
impl ReviewRead for Reads {
    fn presentation_job(&self, _: &Authorized<'_>, _: &str, _: &str) -> Result<Option<Value>> {
        Ok(self.job.clone())
    }
}
struct Clock;
impl Context for Clock {
    fn create_id(&mut self) -> String {
        "snapshot".into()
    }
    fn now(&self) -> String {
        "2026-05-01T12:00:00.000Z".into()
    }
}
fn directory() -> Directory {
    let account = Account {
        profile: json!({"externalAccountId":"a","tenantId":"t","cellId":"west","creatorIdentityId":"c","userId":"editor",
            "connectionStatus":"connected","platform":"deviantart","externalUserId":"user","externalUsername":"Artist 1"}),
        assignments: vec![],
        galleries: vec![
            json!({"externalAccountId":"a","externalCollectionId":"local","externalCollectionExternalId":"uuid","name":"Gallery",
               "publicUrl":"http://www.deviantart.com/artist%201/gallery/456/gallery-name?q=1","presentationJobId":"job"}),
            json!({"externalCollectionId":"local2","externalCollectionExternalId":"2","name":"Featured"}),
            json!({"externalCollectionId":"local3","externalCollectionExternalId":"3","syncStatus":"missing"}),
            json!({"externalCollectionId":"local4","externalCollectionExternalId":"4","availability":"removed"}),
        ],
    };
    Directory {
        tenant: "t".into(),
        cell: "west".into(),
        creator: "c".into(),
        accounts: vec![account],
        publications: vec![
            json!({"collectionId":"album","destination":"site"}),
            json!({"collectionId":"unrelated","destination":"other"}),
        ],
    }
}
fn local() -> Value {
    json!({"tenantId":"t","creatorId":"c","collectionId":"album","title":"Story","metadataRevision":8,
     "description":"<p>Text</p>","coverImage":{"renditionKeys":{"desktop":"d"},"updatedAt":"today","format":"profile"},
     "websiteConnections":[{"destinationId":"web"}]})
}
fn remote() -> Reads {
    Reads {
        rows: vec![
            json!({"externalCollectionId":"uuid","rawMetadata":{"name":"Title","description":"<b>Text</b>","thumb":null}}),
            json!({"externalCollectionId":"2","name":" featured ","rawMetadata":{"name":"Selected"}}),
        ],
        ..Reads::default()
    }
}
fn failed<T>(r: Result<T>, code: &str) {
    let err = r.err().expect("expected failure");
    assert_eq!(err.code, code, "{err}");
}
#[test]
fn catalog_separates_local_ids_remote_identities_and_public_urls() {
    let d = directory();
    let items = d.endpoints(&local(), "editor").unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(
        items[0]["identity"],
        import::platform_identity("deviantart", "user", "uuid")
    );
    assert_eq!(
        items[0]["url"],
        "https://www.deviantart.com/Artist%201/gallery/456"
    );
    assert_eq!(
        items[1]["url"],
        "https://www.deviantart.com/Artist%201/gallery/2"
    );
    assert_eq!(items[2]["identity"], "publication:t:site:album");
    assert_eq!(items[3]["identity"], "website:t:web");
    assert_eq!(items[3]["title"], "Website gallery");
    assert_eq!(d.endpoints(&local(), "other").unwrap(), items[2..]);
    assert_eq!(
        d.gallery("editor", "a", "local").unwrap()["url"],
        "https://www.deviantart.com/Artist%201/gallery"
    );
    for key in ["uuid", "local3", "local4", ""] {
        failed(d.gallery("editor", "a", key), "permission_denied")
    }
}
#[test]
fn gallery_links_never_infer_a_numeric_folder_from_a_title_or_untrusted_url() {
    for invalid in [
        "https://example.invalid/abc/gallery/1",
        "https://abc@www.deviantart.com/abc/gallery/1",
        "https://www.deviantart.com:444/abc/gallery/1",
        "https://www.deviantart.com/other/gallery/1",
        "https://www.deviantart.com/abc/gallery/bad-id",
        "https://www.deviantart.com/abc/gallery/1/a/b",
    ] {
        assert_eq!(
            gallery::url("abc", "uuid", Some(invalid)).unwrap(),
            "https://www.deviantart.com/abc/gallery"
        );
    }
    assert_eq!(
        gallery::url("abc", "8", Some("https://deviantart.com/AbC/gallery/987")).unwrap(),
        "https://www.deviantart.com/abc/gallery/8"
    );
    assert_eq!(
        gallery::url("a/!", "uuid", None).unwrap(),
        "https://www.deviantart.com/a%2F!/gallery"
    );
    assert!(gallery::url("", "4", None).is_none());
}
#[test]
fn assignment_rows_override_legacy_ownership_and_reject_foreign_data() {
    let mut d = directory();
    let c = local();
    let ep = d.gallery("editor", "a", "local").unwrap();
    let mut reader = remote();
    d.accounts[0].assignments = vec![json!({"creatorIdentityId":"other"})];
    failed(
        d.observe(&mut Clock, &mut reader, &c, &empty_state(), "editor", &ep),
        "permission_denied",
    );
    assert_eq!(reader.calls, 0);
    assert_eq!(d.endpoints(&c, "editor").unwrap().len(), 2);
    d.accounts[0]
        .assignments
        .push(json!({"creatorIdentityId":"c"}));
    assert_eq!(
        d.authorize("editor", "a").unwrap().username(),
        Some("Artist 1")
    );
    d.accounts[0].galleries[0]["externalAccountId"] = json!("elsewhere");
    failed(d.authorize("editor", "a"), "permission_denied");
    let mut d = directory();
    d.accounts[0].profile["externalUserId"] = Value::Null;
    failed(d.authorize("editor", "a"), "unavailable_value");
    d.accounts[0].profile["externalUserId"] = json!("new");
    failed(d.capabilities(&c, "editor", &ep), "permission_denied");
    for (key, value) in [
        ("creatorId", "wrong"),
        ("tenantId", "wrong"),
        ("cellId", "east"),
        ("status", "deleted"),
    ] {
        let mut foreign = c.clone();
        foreign[key] = json!(value);
        failed(d.endpoints(&foreign, "editor"), "permission_denied");
    }
}
#[test]
fn native_publication_is_independent_and_website_is_unavailable() {
    let d = directory();
    let mut reader = remote();
    let mut c = local();
    c["publicMetadata"] = json!({"title":"Public"});
    let ep = d.endpoints(&c, "editor").unwrap();
    let mut state = empty_state();
    let observe = |r: &mut Reads, c: &Value, state: &Value, ep: &Value| {
        d.observe(&mut Clock, r, c, state, "editor", ep)
    };
    let current = observe(&mut reader, &c, &state, &ep[2]).unwrap();
    assert_eq!(current.snapshot["fields"]["title"]["value"], "Public");
    assert_eq!(current.snapshot["remoteVersion"], "8");
    state["published"]["publication:t:site:album"] =
        json!({"nativeRevision":3,"values":{"title":"Stored"}});
    let previous = observe(&mut reader, &c, &state, &ep[2]).unwrap();
    assert_eq!(previous.snapshot["fields"]["title"]["value"], "Stored");
    assert_eq!(previous.snapshot["remoteVersion"], "3");
    assert_eq!(previous.capabilities, native_capabilities());
    let web = observe(&mut reader, &c, &state, &ep[3]).unwrap();
    assert_eq!(web.capabilities["automatic"], false);
    assert_eq!(web.snapshot["hashes"], json!({}));
    c["websiteConnections"] = json!([]);
    failed(
        observe(&mut reader, &c, &state, &ep[3]),
        "permission_denied",
    );
    let mut edited = ep[2].clone();
    edited["identity"] = json!("publication:t:site:other");
    failed(
        observe(&mut reader, &c, &state, &edited),
        "permission_denied",
    );
    assert_eq!(reader.calls, 0);
}
#[test]
fn only_current_platform_reads_supply_metadata_and_absence_is_not_clear() {
    let d = directory();
    let c = local();
    let ep = d.gallery("editor", "a", "local").unwrap();
    let mut r = remote();
    let read = |r: &mut Reads| d.observe(&mut Clock, r, &c, &empty_state(), "editor", &ep);
    let observed = read(&mut r).unwrap();
    assert_eq!(observed.capabilities, platform_capabilities());
    assert_eq!(
        observed.snapshot["rawFields"]["description"]["value"],
        "<b>Text</b>"
    );
    assert_eq!(observed.snapshot["fields"]["description"]["value"], "Text");
    assert_eq!(observed.snapshot["fields"]["cover"]["available"], false);
    r.rows[0]["rawMetadata"] = json!({"description":null});
    let explicit = read(&mut r).unwrap();
    assert_eq!(
        explicit.snapshot["fields"]["description"],
        json!({"available":true,"value":null})
    );
    assert_eq!(explicit.snapshot["fields"]["title"]["available"], false);
    r.rows[0]["remoteAccountId"] = json!("switched");
    failed(read(&mut r), "permission_denied");
    r.rows.clear();
    failed(read(&mut r), "route_paused");
}

#[test]
fn review_deduplicates_targets_hides_featured_controls_and_honors_field_overrides() {
    let d = directory();
    let c = local();
    let mut r = remote();
    let mut ep = d.gallery("editor", "a", "local").unwrap();
    ep["title"] = json!("From link");
    let links = [
        json!({"role":"DESTINATION","lifecycle":"PAUSED","endpoint":ep,"fields":["title"],
        "overrides":{"title":"Title","description":"ignored"}}),
        json!({"role":"DESTINATION","lifecycle":"DETACHED","endpoint":{"kind":"platform","platform":"deviantart","accountId":"removed"}}),
    ];
    let mapping = |id: &str| json!({"enabled":true,"authority":"native","collectionId":"album","accountId":"a","remoteGalleryId":id});
    let mappings = [
        mapping("uuid"),
        mapping("2"),
        mapping("uuid"),
        mapping("missing"),
        json!({"enabled":false}),
    ];
    let plan = Review {
        directory: &d,
        collection: &c,
        actor: "editor",
        connections: &links,
        mappings: &mappings,
        can_manage: true,
    };
    let targets = plan.targets().unwrap();
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[0].title, "From link");
    let out = plan.render(&mut Clock, &mut r).unwrap();
    let first = &out["targets"][0];
    let featured = &out["targets"][1];
    assert_eq!(first["title"], "Title");
    assert_eq!(first["canUpdateCover"], true);
    assert_eq!(
        first["fields"][0],
        json!({"field":"title","current":"Title","desired":"Title","override":true,"status":"matching","writable":false})
    );
    assert_eq!(first["fields"][1]["override"], false);
    assert_eq!(first["cover"]["status"], "missing");
    assert_eq!(featured["isFeatured"], true);
    assert_eq!(featured["fields"], json!([]));
    for key in [
        "localGalleryId",
        "cover",
        "canUpdateCover",
        "presentationJob",
    ] {
        assert!(featured.get(key).is_none())
    }
    assert_eq!(r.calls, 3);
    assert!(out["targets"][2]["error"].is_string());
    r.failed = true;
    let masked = plan.render(&mut Clock, &mut r).unwrap();
    assert!(!masked.to_string().contains("private provider diagnostic"));
    assert_eq!(masked["targets"][0]["fields"], json!([]));
    let denied = Review {
        actor: "wrong",
        ..plan
    }
    .render(&mut Clock, &mut r)
    .unwrap();
    assert_eq!(r.calls, 6);
    assert_eq!(denied["targets"][0]["fields"], json!([]));
}
#[test]
fn cover_precedence_requires_source_and_observed_identity_and_safe_thumbnail() {
    let c = local();
    let mut g = json!({"externalCollectionId":"local","coverDeviationId":"123a",
         "coverNativeSource":{"collectionId":"album","sourceKey":"d","updatedAt":"today"}});
    let raw = json!({"thumb":{"deviationid":"123A","thumbs":[{"src":"http://preview.invalid/no"},{"src":"https://user:pw@preview.invalid/no"}],
        "preview":{"src":"https://preview.invalid/yes"}}});
    let current = gallery::cover(&c, &g, &Value::Null, &raw);
    assert_eq!(current["url"], "https://preview.invalid/yes");
    assert_eq!(current["status"], "matching");
    assert_eq!(current["format"], "collection_1x");
    assert_eq!(current["remoteStatus"], "present");
    assert_eq!(
        gallery::cover(&c, &g, &Value::Null, &json!({"thumb":null}))["status"],
        "missing"
    );
    assert_eq!(
        gallery::cover(&c, &g, &Value::Null, &json!({}))["remoteStatus"],
        "unavailable"
    );
    let mut job = json!({"status":"queued","payload":{"coverApplied":true,"useCollectionCover":true,"sourceKey":"d","collectionId":"album"}});
    assert_eq!(
        gallery::cover(&c, &g, &job, &json!({"thumb":null}))["status"],
        "queued"
    );
    assert_eq!(
        gallery::cover(&c, &Value::Null, &job, &raw)["status"],
        "unavailable"
    );
    assert_eq!(
        gallery::cover(&json!({}), &g, &job, &raw)["status"],
        "no_native"
    );
    job["status"] = json!("successful");
    g["coverNativeSource"]["updatedAt"] = json!("yesterday");
    assert_eq!(gallery::cover(&c, &g, &job, &raw)["status"], "changed");
    g["coverNativeSource"] = Value::Null;
    assert_eq!(gallery::cover(&c, &g, &job, &raw)["status"], "matching");
    assert_eq!(
        gallery::cover(&c, &g, &Value::Null, &raw)["status"],
        "unknown"
    );
    g["coverDeviationId"] = json!("other");
    assert_eq!(gallery::cover(&c, &g, &job, &raw)["status"], "changed");
}
