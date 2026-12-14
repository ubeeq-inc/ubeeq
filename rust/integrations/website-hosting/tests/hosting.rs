use reqwest::{Method, Url};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};
use ubeeq_website_hosting::{Draft, Error, Journal, netlify::*, probe::*};

fn marker() -> String {
    "a".repeat(64)
}
fn target() -> Target<'static> {
    Target {
        site: "site",
        account: "account",
        public_url: "https://site.example/",
        git_handoff: false,
    }
}
fn files() -> BTreeMap<String, Vec<u8>> {
    let release = json!({"release":marker()}).to_string();
    [
        ("index.html", "home"),
        ("café/index.html", "gallery"),
        ("assets/main.css", "style"),
        ("assets/photo.png", "photo"),
        ("assets/gallery-viewer.js", "script"),
        ("ubeeq-release.json", &release),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.as_bytes().to_vec()))
    .collect()
}

#[derive(Default)]
struct State {
    trace: Vec<Value>,
    locations: Vec<Value>,
    creating: bool,
    published: bool,
    saved: Option<Draft>,
    armed: bool,
}
struct Fixture(&'static str, Mutex<State>);
fn fixture(mode: &'static str) -> Fixture {
    Fixture(mode, Mutex::default())
}
impl Journal for Fixture {
    async fn begin_draft(&self, release_marker: &str, previous: &str) -> Result<(), Error> {
        let mut s = self.1.lock().unwrap();
        if s.creating {
            return Err(Error::Fenced);
        }
        assert_eq!(release_marker, marker());
        assert_eq!(previous, "old");
        s.creating = true;
        Ok(())
    }
    async fn before_upload(&self) -> Result<(), Error> {
        if self.0 == "revoked" && self.1.lock().unwrap().saved.is_some() {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    async fn save(&self, d: &Draft) -> Result<(), Error> {
        let mut s = self.1.lock().unwrap();
        s.trace
            .push(json!(["saved", d.release_id, d.previous_release_id]));
        s.saved = Some(d.clone());
        Ok(())
    }
    async fn arm(&self, d: &Draft) -> Result<(), Error> {
        let mut s = self.1.lock().unwrap();
        if self.0 == "fenced" || s.armed || s.saved.as_ref() != Some(d) {
            return Err(Error::Fenced);
        }
        s.trace.push(json!(["armed"]));
        s.armed = true;
        Ok(())
    }
}
impl Provider for Fixture {
    async fn delay(&self) {}
    async fn request(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Value, Error> {
        let mut s = self.1.lock().unwrap();
        let data = if body.is_empty() {
            Value::Null
        } else if method == Method::PUT {
            json!(String::from_utf8(body).unwrap())
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        s.trace.push(json!([method.as_str(), path, data]));
        if path == "/api/v1/sites/site" {
            let active = if s.published {
                "new"
            } else if self.0 == "drift" && s.saved.is_some() {
                "other"
            } else {
                "old"
            };
            return Ok(
                json!({"id":"site","account_id":if self.0=="foreign"{"other"}else{"account"},
                "published_deploy":{"id":active},"ssl_url":"https://site.example",
                "repo":{"repo_url":if self.0=="git"{"external"}else{""}}}),
            );
        }
        if path.contains("/deploys?") {
            assert!(s.creating);
            if self.0 == "lost-create" {
                return Err(Error::Unknown);
            }
            let required = if self.0 == "invalid" {
                json!(["unknown"])
            } else {
                json!([data["files"]["/café/index.html"]])
            };
            return Ok(json!({"id":"new","site_id":"site","required":required}));
        }
        if method == Method::PUT {
            assert!(s.saved.is_some());
        }
        if path.ends_with("/restore") {
            assert!(s.armed);
            s.published = true;
            if self.0 == "lost" {
                return Err(Error::Unknown);
            }
        }
        Ok(
            json!({"id":"new","site_id":if self.0=="moved"{"other"}else{"site"},
            "state":if self.0=="waiting"{"preparing"}else{"ready"}}),
        )
    }
}
impl PublicReader for Fixture {
    async fn marker(&self, url: &Url) -> Result<(u16, Vec<u8>), Error> {
        self.1
            .lock()
            .unwrap()
            .locations
            .push(json!(["GET", url.as_str()]));
        Ok((
            200,
            json!({"release":if self.0=="stale"{"old".into()}else{marker()}})
                .to_string()
                .into_bytes(),
        ))
    }
    async fn head(&self, url: &Url) -> Result<(u16, String), Error> {
        self.1
            .lock()
            .unwrap()
            .locations
            .push(json!(["HEAD", url.as_str()]));
        let path = url.path();
        let mime = if self.0 == "bad-mime" {
            "text/plain"
        } else if path.ends_with(".css") {
            "text/css"
        } else if path.ends_with(".js") {
            "application/javascript"
        } else if path.ends_with(".png") {
            "image/png"
        } else {
            "text/html; charset=utf-8"
        };
        Ok((
            if path.contains("ubeeq-missing-") && self.0 != "soft404" {
                404
            } else {
                200
            },
            mime.into(),
        ))
    }
}
async fn run(f: &Fixture) -> Result<Draft, Error> {
    let d = prepare(f, f, &target(), &marker(), &files(), None).await?;
    assert!(activate(f, f, &target(), &d).await?);
    assert!(reconcile(f, &target(), &d).await?);
    assert!(
        verify(f, target().public_url, &marker(), &files())
            .await?
            .confirmed()
    );
    Ok(d)
}
#[tokio::test]
#[ignore = "run via scripts/verify-website-hosting-rust.mjs"]
async fn node_wire_contract() {
    let f = fixture("");
    run(&f).await.unwrap();
    let s = f.1.lock().unwrap();
    let expected: Value = serde_json::from_str(&std::env::var("HOSTING_WIRE").unwrap()).unwrap();
    assert_eq!(json!(s.trace), expected["trace"]);
    assert_eq!(json!(s.locations), expected["locations"]);
}
#[tokio::test]
async fn resume_never_allocates_a_second_draft() {
    let f = fixture("");
    let first = prepare(&f, &f, &target(), &marker(), &files(), None)
        .await
        .unwrap();
    let resumed = prepare(&f, &f, &target(), &marker(), &files(), Some(first.clone()))
        .await
        .unwrap();
    assert_eq!(first, resumed);
    assert!(activate(&f, &f, &target(), &resumed).await.unwrap());
    let s = f.1.lock().unwrap();
    assert_eq!(s.trace.iter().filter(|v| v[0] == "POST").count(), 2);
}
#[tokio::test]
async fn lost_promotion_response_requires_only_reads() {
    let f = fixture("lost");
    assert_eq!(run(&f).await, Err(Error::Unknown));
    let draft = f.1.lock().unwrap().saved.clone().unwrap();
    assert!(reconcile(&f, &target(), &draft).await.unwrap());
    assert_eq!(activate(&f, &f, &target(), &draft).await, Err(Error::Drift));
    assert_eq!(
        f.1.lock()
            .unwrap()
            .trace
            .iter()
            .filter(|v| v[1].as_str().is_some_and(|p| p.ends_with("/restore")))
            .count(),
        1
    );
}
#[tokio::test]
async fn reject_before_promotion() {
    for (mode, error) in [
        ("foreign", Error::InvalidTarget),
        ("git", Error::GitConflict),
        ("invalid", Error::InvalidResponse),
        ("revoked", Error::Fenced),
        ("drift", Error::Drift),
        ("waiting", Error::Processing),
        ("moved", Error::InvalidTarget),
        ("fenced", Error::Fenced),
    ] {
        let f = fixture(mode);
        assert_eq!(run(&f).await, Err(error), "{mode}");
        let s = f.1.lock().unwrap();
        assert!(!s.armed && !s.published);
        if matches!(mode, "invalid" | "revoked") {
            assert!(!s.trace.iter().any(|v| v[0] == "PUT"));
        }
    }
}
#[tokio::test]
async fn public_probes_require_marker_mime_and_missing_page() {
    for mode in ["stale", "bad-mime", "soft404", "ok"] {
        let f = fixture(mode);
        let evidence = verify(&f, target().public_url, &marker(), &files())
            .await
            .unwrap();
        assert_eq!(evidence.confirmed(), mode == "ok");
        assert_eq!(
            evidence.locations.len(),
            if mode == "stale" { 1 } else { 7 }
        );
    }
}
#[tokio::test]
async fn unsafe_paths_never_reach_transport() {
    for name in ["/absolute", "../escape", "%2e%2e/doc", "x?query", "a\\b"] {
        let mut files = files();
        files.insert(name.into(), vec![]);
        let f = fixture("");
        assert_eq!(
            prepare(&f, &f, &target(), &marker(), &files, None).await,
            Err(Error::InvalidArtifact)
        );
        assert!(f.1.lock().unwrap().trace.is_empty());
    }
}

#[tokio::test]
async fn ambiguous_create_cannot_be_replayed() {
    let f = fixture("lost-create");
    assert_eq!(run(&f).await, Err(Error::Unknown));
    assert_eq!(run(&f).await, Err(Error::Fenced));
    let state = f.1.lock().unwrap();
    assert_eq!(state.trace.iter().filter(|v| v[0] == "POST").count(), 1);
    assert!(!state.armed);
}

#[tokio::test]
async fn public_transport_requires_authorization_before_connecting() {
    struct Deny;
    impl AuthorizeAddress for Deny {
        async fn authorize(&self, url: &Url) -> Result<std::net::IpAddr, Error> {
            assert_eq!(url.domain(), Some("site.example"));
            Err(Error::Fenced)
        }
    }
    let reader = PublicHttp(Deny);
    let url = Url::parse("https://site.example/").unwrap();
    assert_eq!(reader.head(&url).await, Err(Error::Fenced));
    assert_eq!(reader.marker(&url).await, Err(Error::Fenced));
    for unsafe_url in [
        "http://site.example/",
        "https://127.0.0.1/",
        "https://user@site.example/",
    ] {
        assert_eq!(
            reader.head(&Url::parse(unsafe_url).unwrap()).await,
            Err(Error::InvalidTarget)
        );
    }
}
