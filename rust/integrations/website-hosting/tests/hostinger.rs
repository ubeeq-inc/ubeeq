use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};
use ubeeq_website_hosting::{Error, hostinger::*};

#[derive(Default)]
struct Fake {
    trace: Mutex<Vec<Value>>,
    checkpoint: Mutex<Option<Checkpoint>>,
    uploaded: Mutex<Vec<u8>>,
    fault: Mutex<&'static str>,
}
impl Fake {
    fn set(&self, f: &'static str) {
        *self.fault.lock().unwrap() = f
    }
    fn cp(&self) -> Option<Checkpoint> {
        self.checkpoint.lock().unwrap().clone()
    }
    fn count(&self, suffix: &str) -> usize {
        self.trace
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v[1].as_str().unwrap().ends_with(suffix))
            .count()
    }
}
impl Journal for Fake {
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    async fn guard(&self) -> Result<(), Error> {
        Ok(())
    }
    async fn save(&self, c: &Checkpoint) -> Result<(), Error> {
        assert!(!c.deploy_requested);
        *self.checkpoint.lock().unwrap() = Some(c.clone());
        Ok(())
    }
    async fn arm(&self, c: &Checkpoint) -> Result<(), Error> {
        let mut current = self.checkpoint.lock().unwrap();
        if current.as_ref().unwrap().deploy_requested || *self.fault.lock().unwrap() == "fenced" {
            return Err(Error::Fenced);
        }
        assert!(c.uploaded && c.deploy_requested);
        *current = Some(c.clone());
        Ok(())
    }
}
impl Transport for Fake {
    async fn api(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        self.trace.lock().unwrap().push(json!([
            if body.is_none() { "GET" } else { "POST" },
            path,
            body
        ]));
        let fault = *self.fault.lock().unwrap();
        if path.contains("/websites?") {
            let mut site = json!({"username":"user","domain":"site.example","client_id":42,"website_type":"other","is_enabled":true,"vhost_type":"main"});
            if fault == "account" {
                site["client_id"] = json!(12)
            }
            if fault == "builder" {
                site["website_type"] = json!("builder")
            }
            if fault == "changed" && self.cp().is_some_and(|c| c.uploaded) {
                site["username"] = json!("other")
            }
            if fault == "pages" && path.ends_with("page=1") {
                return Ok(json!({"data":[],"meta":{"last_page":2}}));
            }
            return Ok(json!({"data":[site]}));
        }
        if path.contains("/onboardings") {
            return Ok(if fault == "pending" {
                json!([{"domain":"site.example","status":"pending"}])
            } else {
                json!([])
            });
        }
        if path.ends_with("/settings") {
            return Ok(json!({"is_enabled":fault=="git"}));
        }
        if path.ends_with("/repositories") {
            return Ok(json!({"data":[]}));
        }
        if path.contains("/files?") {
            return Ok(if fault == "occupied" {
                json!({"items":[{"name":"other"}],"total_items":1})
            } else {
                json!({"items":[],"total_items":0})
            });
        }
        if path.ends_with("/upload-urls") {
            return Ok(
                json!({"url":if fault=="host"{"https://srv42-files.hstgr.io.invalid/"}else{"https://srv42-files.hstgr.io/data/"},"auth_key":"temporary","rest_auth_key":"temporary-rest"}),
            );
        }
        assert!(path.ends_with("/deploy"));
        assert!(self.cp().unwrap().deploy_requested);
        if fault == "lost" {
            return Err(Error::Unknown);
        }
        Ok(json!({}))
    }
    async fn upload(&self, s: &Session, t: Tus<'_>) -> Result<Reply, Error> {
        assert_eq!(s.auth, "temporary");
        assert_eq!(s.rest_auth, "temporary-rest");
        let fault = *self.fault.lock().unwrap();
        let mut bytes = self.uploaded.lock().unwrap();
        let mut trace = self.trace.lock().unwrap();
        match t {
            Tus::Head => {
                trace.push(json!(["HEAD", s.url.as_str()]));
                Ok(Reply {
                    status: 200,
                    length: Some(if fault == "length" { 1 } else { 1048579 }),
                    offset: Some(if fault == "offset" {
                        usize::MAX
                    } else {
                        bytes.len()
                    }),
                })
            }
            Tus::Create(n) => {
                assert_eq!(self.cp().unwrap().offset, 0);
                assert!(bytes.is_empty());
                trace.push(json!(["POST", s.url.as_str(), n]));
                Ok(Reply {
                    status: 201,
                    length: None,
                    offset: None,
                })
            }
            Tus::Patch(n, b) => {
                assert_eq!(bytes.len(), n);
                bytes.extend_from_slice(b);
                trace.push(json!(["PATCH", s.url.as_str(), n, b.len()]));
                if fault == "patch" {
                    return Err(Error::Unknown);
                }
                Ok(Reply {
                    status: 204,
                    length: None,
                    offset: Some(bytes.len()),
                })
            }
        }
    }
}
async fn run(f: &Fake) -> Result<(), Error> {
    let marker = "a".repeat(64);
    let files = BTreeMap::from([
        ("index.html".into(), b"home".to_vec()),
        (
            "ubeeq-release.json".into(),
            json!({"release":marker}).to_string().into_bytes(),
        ),
    ]);
    let t = target();
    let r = Release {
        attempt_id: "example",
        marker: &marker,
        archive: &vec![7; 1048579],
        files: &files,
    };
    publish(
        f,
        f,
        &t,
        &r,
        &Policy {
            max_archive_bytes: 50 * 1024 * 1024,
            upload_hosts: &[],
        },
        f.cp().as_ref(),
    )
    .await
}
#[tokio::test]
async fn resume_with_authoritative_offset_and_no_duplicate_activation() {
    let f = Fake::default();
    f.set("patch");
    assert_eq!(run(&f).await, Err(Error::Unknown));
    assert_eq!(f.cp().unwrap().offset, 0);
    assert_eq!(f.uploaded.lock().unwrap().len(), 1048576);
    for fault in ["length", "offset"] {
        f.set(fault);
        assert_eq!(run(&f).await, Err(Error::Drift))
    }
    f.set("lost");
    assert_eq!(run(&f).await, Err(Error::Unknown));
    assert_eq!(*f.uploaded.lock().unwrap(), vec![7; 1048579]);
    let n = f.trace.lock().unwrap().len();
    run(&f).await.unwrap();
    assert_eq!(f.trace.lock().unwrap().len(), n);
    assert_eq!(f.count("/deploy"), 1);
}
#[tokio::test]
async fn refuse_unsafe_replacement_and_untrusted_uploads() {
    for (fault, err) in [
        ("account", Error::InvalidTarget),
        ("builder", Error::InvalidTarget),
        ("pending", Error::Processing),
        ("git", Error::GitConflict),
        ("occupied", Error::Drift),
        ("host", Error::InvalidTarget),
        ("changed", Error::InvalidTarget),
        ("fenced", Error::Fenced),
    ] {
        let f = Fake::default();
        f.set(fault);
        assert_eq!(run(&f).await, Err(err), "{fault}");
        assert_eq!(f.count("/deploy"), 0);
        if !matches!(fault, "changed" | "fenced") {
            assert!(f.uploaded.lock().unwrap().is_empty())
        }
    }
}
#[tokio::test]
async fn reject_stale_or_mismatched_checkpoint() {
    let f = Fake::default();
    f.set("patch");
    assert_eq!(run(&f).await, Err(Error::Unknown));
    f.checkpoint.lock().unwrap().as_mut().unwrap().started_ms = 1;
    assert_eq!(run(&f).await, Err(Error::Rejected));
    f.checkpoint.lock().unwrap().as_mut().unwrap().archive = "another.zip".into();
    assert_eq!(run(&f).await, Err(Error::Drift));
    assert_eq!(f.count("/upload-urls"), 1);
}
#[tokio::test]
async fn complete_discovery_before_start() {
    let f = Fake::default();
    f.set("pages");
    run(&f).await.unwrap();
    assert_eq!(f.count("page=2"), 3);
}
#[tokio::test]
#[ignore = "driven by the local TypeScript comparison"]
async fn node_hostinger_contract() {
    let f = Fake::default();
    run(&f).await.unwrap();
    let expected: Value = serde_json::from_str(&std::env::var("HOSTINGER_WIRE").unwrap()).unwrap();
    assert_eq!(json!(*f.trace.lock().unwrap()), expected);
}
fn target() -> Target<'static> {
    Target {
        account: "42",
        username: "user",
        domain: "site.example",
        public_url: "https://site.example/",
        base_path: "/",
        adoption: "replace_root",
        active_release: None,
    }
}

struct PublicSite(&'static str, bool);
impl ubeeq_website_hosting::probe::PublicReader for PublicSite {
    async fn marker(&self, url: &reqwest::Url) -> Result<(u16, Vec<u8>), Error> {
        assert_eq!(url.as_str(), "https://site.example/ubeeq-release.json");
        Ok((
            200,
            json!({"release":self.0.repeat(64)})
                .to_string()
                .into_bytes(),
        ))
    }
    async fn content(&self, url: &reqwest::Url) -> Result<(u16, String, Vec<u8>), Error> {
        assert_eq!(url.path(), "/");
        Ok((200, "text/html".into(), b"home".to_vec()))
    }
    async fn head(&self, url: &reqwest::Url) -> Result<(u16, String), Error> {
        Ok((
            if url.path().starts_with("/ubeeq-missing-") && self.1 {
                404
            } else {
                200
            },
            "text/html".into(),
        ))
    }
}
#[tokio::test]
async fn require_matching_marker_and_public_paths() {
    let marker = "a".repeat(64);
    let files = BTreeMap::from([
        ("index.html".into(), b"home".to_vec()),
        (
            "ubeeq-release.json".into(),
            json!({"release":marker}).to_string().into_bytes(),
        ),
    ]);
    let r = Release {
        attempt_id: "example",
        marker: &marker,
        archive: b"fixture",
        files: &files,
    };
    assert!(
        !reconcile(&PublicSite("b", true), &target(), &r)
            .await
            .unwrap()
            .confirmed()
    );
    assert!(
        !reconcile(&PublicSite("a", false), &target(), &r)
            .await
            .unwrap()
            .confirmed()
    );
    assert!(
        reconcile(&PublicSite("a", true), &target(), &r)
            .await
            .unwrap()
            .confirmed()
    );
    let mut changed = files.clone();
    changed.insert("index.html".into(), b"new".to_vec());
    let stale = Release {
        files: &changed,
        ..r
    };
    let observed = reconcile(&PublicSite("a", true), &target(), &stale)
        .await
        .unwrap();
    assert!(!observed.confirmed());
    assert_eq!(observed.reasons, ["file_hash_mismatch"]);
}
