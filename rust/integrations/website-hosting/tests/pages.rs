use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};
use ubeeq_website_hosting::{Error, pages::*};
const MARKER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ATTEMPT: Attempt = Attempt {
    id: "attempt-1",
    marker: MARKER,
};
const TARGET: Target = Target {
    account: "0123456789abcdef0123456789abcdef",
    project: "sample",
    remote_id: "project",
    branch: "main",
    public_url: "https://site.example/",
    active_release: Some("old"),
};
fn files() -> BTreeMap<String, Vec<u8>> {
    let marker = json!({"release":MARKER}).to_string();
    [
        ("ubeeq-release.json", marker.as_str()),
        ("index.html", "home"),
        ("café/index.html", "home"),
        ("_redirects", "/old / 301"),
        ("_headers", "/*"),
        ("assets/main.css", "test"),
    ]
    .into_iter()
    .map(|(p, v)| (p.into(), v.as_bytes().to_vec()))
    .collect()
}
#[derive(Default)]
struct State {
    armed: bool,
    saved: bool,
    posts: usize,
    uploads: Vec<Value>,
    fields: Value,
    fail: &'static str,
}
#[derive(Default)]
struct Mock(Mutex<State>);
impl Journal for Mock {
    async fn before_upload(&self) -> Result<(), Error> {
        if self.0.lock().unwrap().fail == "revoked" {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    async fn arm(&self, _: &Attempt<'_>, _: &str) -> Result<(), Error> {
        let mut s = self.0.lock().unwrap();
        if s.armed {
            return Err(Error::Fenced);
        }
        s.armed = true;
        Ok(())
    }
    async fn save(&self, id: &str) -> Result<(), Error> {
        assert_eq!(id, "new");
        let mut s = self.0.lock().unwrap();
        if s.fail == "checkpoint" {
            return Err(Error::Fenced);
        }
        s.saved = true;
        Ok(())
    }
}
impl Provider for Mock {
    async fn request(&self, r: Request<'_>) -> Result<Value, Error> {
        let mut s = self.0.lock().unwrap();
        let root = "0123456789abcdef0123456789abcdef/pages/projects/sample";
        match r {
            Request::Assets {
                jwt,
                operation,
                body,
            } => {
                assert_eq!(jwt, "temp");
                match operation {
                    "check-missing" => {
                        if s.fail == "bad" {
                            return Ok(json!([body["hashes"][0], "bogus"]));
                        }
                        Ok(body["hashes"].clone())
                    }
                    "upload" => {
                        s.uploads.push(body[0].clone());
                        Ok(Value::Null)
                    }
                    "upsert-hashes" => Ok(Value::Null),
                    _ => panic!(),
                }
            }
            Request::Deploy {
                path,
                fields,
                files,
            } => {
                assert_eq!(path, format!("{root}/deployments"));
                assert!(s.armed);
                assert_eq!(files["_redirects"], b"/old / 301");
                s.posts += 1;
                s.fields = fields;
                if s.fail == "lost" {
                    return Err(Error::Unknown);
                }
                Ok(json!({"id":"new"}))
            }
            Request::Read(path) => {
                if path == root {
                    if s.fail == "git" && !s.uploads.is_empty() {
                        return Ok(
                            json!({"id":"project","production_branch":"main","domains":["site.example"],"source":{"type":"github"}}),
                        );
                    }
                    let live = if s.fail == "drift" && !s.uploads.is_empty() {
                        "other"
                    } else if s.posts == 0 || s.fail == "pending" {
                        "old"
                    } else {
                        "new"
                    };
                    return Ok(
                        json!({"id":"project","production_branch":"main","domains":["site.example"],"canonical_deployment":{"id":live}}),
                    );
                }
                if path == format!("{root}/upload-token") {
                    return Ok(json!({"jwt":"temp"}));
                }
                let d = json!({"id":"new","environment":"production","deployment_trigger":{"metadata":s.fields},"latest_stage":{"status":"success"}});
                if path == format!("{root}/deployments?env=production&per_page=100") {
                    return Ok(if s.fail == "ambiguous" {
                        json!([d, d])
                    } else {
                        json!([d])
                    });
                }
                assert_eq!(path, format!("{root}/deployments/new"));
                Ok(d)
            }
        }
    }
}
#[tokio::test]
async fn recovery_only_accepts_one_matching_attempt() {
    let m = Mock::default();
    m.0.lock().unwrap().fail = "lost";
    assert_eq!(
        publish(&m, &m, &TARGET, &ATTEMPT, &files()).await,
        Err(Error::Unknown)
    );
    assert_eq!(
        reconcile(&m, &TARGET, &ATTEMPT, None).await,
        Ok(Outcome::Activated("new".into()))
    );
    m.0.lock().unwrap().fail = "ambiguous";
    assert_eq!(
        reconcile(&m, &TARGET, &ATTEMPT, None).await,
        Ok(Outcome::Unknown)
    );
    let other = Attempt {
        id: "other",
        marker: MARKER,
    };
    assert_eq!(
        reconcile(&m, &TARGET, &other, Some("new")).await,
        Err(Error::InvalidTarget)
    );
    assert_eq!(m.0.lock().unwrap().posts, 1);
}
#[tokio::test]
async fn guard_mutations_and_wait_for_canonical_release() {
    for (fail, expected) in [
        ("bad", Err(Error::InvalidResponse)),
        ("revoked", Err(Error::Fenced)),
        ("drift", Err(Error::Drift)),
        ("git", Err(Error::GitConflict)),
        ("pending", Ok(Outcome::Pending("new".into()))),
    ] {
        let m = Mock::default();
        m.0.lock().unwrap().fail = fail;
        assert_eq!(publish(&m, &m, &TARGET, &ATTEMPT, &files()).await, expected);
        let s = m.0.lock().unwrap();
        assert_eq!(s.posts, usize::from(fail == "pending"));
        if fail == "bad" || fail == "revoked" {
            assert!(s.uploads.is_empty())
        }
    }
}
#[tokio::test]
#[ignore = "run via verify-website-hosting-rust.mjs"]
async fn node_pages_contract() {
    let expected: Value = serde_json::from_str(&std::env::var("PAGES_WIRE").unwrap()).unwrap();
    let m = Mock::default();
    assert_eq!(
        publish(&m, &m, &TARGET, &ATTEMPT, &files()).await,
        Ok(Outcome::Activated("new".into()))
    );
    let mut s = m.0.lock().unwrap();
    assert!(s.saved);
    s.fields["manifest"] = serde_json::from_str(s.fields["manifest"].as_str().unwrap()).unwrap();
    assert_eq!(s.fields, expected["fields"]);
    assert_eq!(s.uploads.len(), 3);
    for u in &s.uploads {
        assert!(expected["uploads"].as_array().unwrap().contains(u))
    }
}
#[tokio::test]
async fn checkpoint_failure_keeps_activation_reserved() {
    let m = Mock::default();
    m.0.lock().unwrap().fail = "checkpoint";
    assert_eq!(
        publish(&m, &m, &TARGET, &ATTEMPT, &files()).await,
        Err(Error::Fenced)
    );
    {
        let s = m.0.lock().unwrap();
        assert!(!s.saved && s.armed);
    }
    assert_eq!(
        reconcile(&m, &TARGET, &ATTEMPT, None).await,
        Ok(Outcome::Activated("new".into()))
    );
    let s = m.0.lock().unwrap();
    assert_eq!(s.posts, 1);
    assert_eq!(s.uploads.len(), 3);
}
#[tokio::test]
async fn reject_unsafe_inputs_before_contact() {
    let m = Mock::default();
    let mut wrong = files();
    wrong.insert(
        "ubeeq-release.json".into(),
        br#"{"release":"other"}"#.to_vec(),
    );
    assert_eq!(
        publish(&m, &m, &TARGET, &ATTEMPT, &wrong).await,
        Err(Error::InvalidArtifact)
    );
    let mut f = files();
    f.insert("../escape".into(), vec![]);
    assert_eq!(
        publish(&m, &m, &TARGET, &ATTEMPT, &f).await,
        Err(Error::InvalidArtifact)
    );
    for name in ["../sample", "sample?x", "sample/other", ""] {
        let target = Target {
            project: name,
            ..TARGET
        };
        assert_eq!(
            publish(&m, &m, &target, &ATTEMPT, &files()).await,
            Err(Error::InvalidTarget)
        );
    }
}
