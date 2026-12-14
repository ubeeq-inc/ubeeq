use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};
use ubeeq_aws_website_hosting::*;
const SITE: &str = "40ca6576adadd8e66bf66c6b32226b10";
const HOST: &str = "40ca6576adadd8e66bf66c6b32226b10.example.test";
fn target() -> Target<'static> {
    Target {
        workspace: "space",
        id: "target",
        account: "fixture",
        site: SITE,
        owner: "owner",
        public_url: "https://40ca6576adadd8e66bf66c6b32226b10.example.test/",
        base_path: "/",
        active_generation: 0,
        active_release: None,
    }
}
fn profile() -> Profile<'static> {
    Profile {
        account: "fixture",
        url_template: "https://{site}.example.test/",
    }
}
fn files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("index.html".into(), b"home".to_vec()),
        (format!("assets/{}.png", "b".repeat(64)), b"asset".to_vec()),
        (
            "embedding.json".into(),
            br#"{"mode":"selected","origins":["https://site.test","https://a.test"]}"#.to_vec(),
        ),
    ])
}
#[derive(Default)]
struct State {
    objects: BTreeMap<String, (String, u64, String)>,
    keys: BTreeMap<String, Value>,
    version: u64,
    batches: Vec<usize>,
    armed: Vec<u64>,
    fault: &'static str,
}
#[derive(Default)]
struct Fake(Mutex<State>);
impl Fake {
    fn fault(&self, fault: &'static str) {
        self.0.lock().unwrap().fault = fault
    }
    fn snapshot(&self) -> Value {
        let s = self.0.lock().unwrap();
        json!({"objects":s.objects,"keys":s.keys})
    }
}
impl Store for Fake {
    fn account(&self) -> &str {
        "fixture"
    }
    async fn inspect(&self, hostname: &str, embedding: bool) -> Result<()> {
        assert_eq!(hostname, HOST);
        if embedding && self.0.lock().unwrap().fault == "embedding" {
            return Err(Error::Infrastructure);
        }
        Ok(())
    }
    async fn head(&self, key: &str) -> Result<Option<(String, u64)>> {
        let s = self.0.lock().unwrap();
        Ok(s.objects
            .get(key)
            .map(|(sha, len, _)| (sha.clone(), if s.fault == "corrupt" { 0 } else { *len })))
    }
    async fn create(&self, key: &str, bytes: &[u8], mime: &str, checksum: &str) -> Result<()> {
        self.0.lock().unwrap().objects.entry(key.into()).or_insert((
            checksum.into(),
            bytes.len() as u64,
            mime.into(),
        ));
        Ok(())
    }
    async fn version(&self) -> Result<String> {
        Ok(self.0.lock().unwrap().version.to_string())
    }
    async fn get(&self, key: &str) -> Result<Option<Value>> {
        Ok(self.0.lock().unwrap().keys.get(key).cloned())
    }
    async fn update(&self, version: &str, values: &[(String, String)]) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        assert!((1..=50).contains(&values.len()));
        if s.version.to_string() != version || s.fault == "etag" {
            return Err(Error::Drift);
        }
        s.batches.push(values.len());
        s.version += 1;
        for (k, v) in values {
            s.keys.insert(k.clone(), serde_json::from_str(v).unwrap());
            if k.starts_with("asset:") {
                match s.fault {
                    "suspend" => {
                        s.keys.insert(format!("deny:{SITE}"), json!(1));
                    }
                    "takeover" => {
                        s.keys
                            .insert(format!("host:{HOST}"), json!({"site":SITE,"owner":"other"}));
                    }
                    _ => {}
                }
            }
            if k.starts_with("host:") && s.fault == "lost" {
                return Err(Error::Unknown);
            }
        }
        Ok(())
    }
}
impl Journal for Fake {
    async fn guard(&self) -> Result<()> {
        if self.0.lock().unwrap().fault == "revoked" {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    async fn arm(&self, n: u64, _: &str) -> Result<()> {
        self.guard().await?;
        let mut s = self.0.lock().unwrap();
        if s.armed.contains(&n) {
            return Err(Error::Fenced);
        }
        s.armed.push(n);
        Ok(())
    }
}
async fn lifecycle(lost: bool) -> Value {
    let f = Fake::default();
    let p = profile();
    let mut t = target();
    let r = Release {
        digest: &"a".repeat(64),
        files: &files(),
    };
    prepare(&f, &f, &p, &t, &r).await.unwrap();
    if lost {
        f.fault("lost")
    }
    let result = activate(&f, &f, &p, &t, 1, Some(&r)).await;
    if lost {
        assert_eq!(result, Err(Error::Unknown))
    } else {
        assert_eq!(result.unwrap(), r.digest)
    }
    let v = f.version().await.unwrap();
    assert!(reconcile(&f, &p, &t, 1, Some(&r)).await.unwrap());
    assert_eq!(
        activate(&f, &f, &p, &t, 1, Some(&r)).await,
        Err(Error::Drift)
    );
    assert_eq!(f.version().await.unwrap(), v);
    let active = f.snapshot();
    f.fault("");
    t.active_generation = 1;
    t.active_release = Some(r.digest);
    set_suspended(&f, &f, &p, &t, true).await.unwrap();
    assert_eq!(
        activate(&f, &f, &p, &t, 2, Some(&r)).await,
        Err(Error::Suspended)
    );
    set_suspended(&f, &f, &p, &t, false).await.unwrap();
    assert_eq!(
        activate(&f, &f, &p, &t, 2, None).await.unwrap(),
        "disabled-2"
    );
    assert!(reconcile(&f, &p, &t, 2, None).await.unwrap());
    json!([active, f.snapshot()])
}
#[tokio::test]
async fn lost_response_is_observation_only() {
    assert_eq!(lifecycle(true).await, lifecycle(false).await)
}
#[tokio::test]
async fn scope_and_storage_fail_closed() {
    let r = Release {
        digest: &"a".repeat(64),
        files: &files(),
    };
    let f = Fake::default();
    let mut t = target();
    t.workspace = "elsewhere";
    assert_eq!(
        prepare(&f, &f, &profile(), &t, &r).await,
        Err(Error::Identity)
    );
    for (fault, e) in [
        ("embedding", Error::Infrastructure),
        ("revoked", Error::Fenced),
        ("corrupt", Error::Drift),
        ("etag", Error::Drift),
    ] {
        f.fault(fault);
        assert_eq!(prepare(&f, &f, &profile(), &target(), &r).await, Err(e));
        assert!(f.0.lock().unwrap().keys.is_empty());
    }
}
#[tokio::test]
async fn recheck_ownership_and_deny_gate_after_grants() {
    for (fault, err) in [("suspend", Error::Suspended), ("takeover", Error::Identity)] {
        let f = Fake::default();
        let r = Release {
            digest: &"a".repeat(64),
            files: &files(),
        };
        prepare(&f, &f, &profile(), &target(), &r).await.unwrap();
        f.fault(fault);
        assert_eq!(
            activate(&f, &f, &profile(), &target(), 1, Some(&r)).await,
            Err(err)
        );
        assert_ne!(
            f.snapshot()["keys"][format!("host:{HOST}")]["state"],
            "active"
        );
    }
}
#[tokio::test]
async fn bounded_batches_and_retained_asset_drift() {
    let f = Fake::default();
    let mut files = files();
    for n in 0..99 {
        files.insert(format!("{n}.html"), vec![1]);
    }
    let r = Release {
        digest: &"a".repeat(64),
        files: &files,
    };
    prepare(&f, &f, &profile(), &target(), &r).await.unwrap();
    assert_eq!(f.0.lock().unwrap().batches, [50, 50, 1]);
    let t = Target {
        active_generation: 1,
        ..target()
    };
    files.insert(format!("assets/{}.png", "b".repeat(64)), vec![1]);
    let changed = Release {
        digest: &"c".repeat(64),
        files: &files,
    };
    assert_eq!(
        prepare(&f, &f, &profile(), &t, &changed).await,
        Err(Error::Drift)
    );
}
#[tokio::test]
async fn reject_unsafe_artifacts_before_writes() {
    for (name, value) in [
        ("../file", "bad"),
        (
            "embedding.json",
            r#"{"mode":"selected","origins":["https://site.test; script-src *"]}"#,
        ),
    ] {
        let f = Fake::default();
        let mut files = files();
        files.insert(name.into(), value.as_bytes().to_vec());
        assert_eq!(
            prepare(
                &f,
                &f,
                &profile(),
                &target(),
                &Release {
                    digest: &"a".repeat(64),
                    files: &files
                }
            )
            .await,
            Err(Error::Artifact)
        );
        assert!(f.0.lock().unwrap().objects.is_empty());
    }
}
#[tokio::test]
#[ignore = "driven by the local TypeScript adapter"]
async fn node_managed_contract() {
    let expected: Value =
        serde_json::from_str(&std::env::var("AWS_HOSTING_WIRE").unwrap()).unwrap();
    assert_eq!(lifecycle(false).await, expected)
}

#[tokio::test]
async fn mismatched_profile_and_release_are_rejected() {
    let f = Fake::default();
    let r = Release {
        digest: &"a".repeat(64),
        files: &files(),
    };
    let p = profile();
    let t = target();
    for wrong in [
        Target {
            account: "other",
            ..target()
        },
        Target {
            public_url: "https://other.example.test/",
            ..target()
        },
        Target {
            base_path: "/other/",
            ..target()
        },
    ] {
        assert_eq!(prepare(&f, &f, &p, &wrong, &r).await, Err(Error::Identity));
    }
    prepare(&f, &f, &p, &t, &r).await.unwrap();
    activate(&f, &f, &p, &t, 1, Some(&r)).await.unwrap();
    let wrong = Target {
        active_generation: 1,
        active_release: Some("other"),
        ..target()
    };
    assert_eq!(
        activate(&f, &f, &p, &wrong, 2, None).await,
        Err(Error::Drift)
    );
    let other = Release {
        digest: &"c".repeat(64),
        files: r.files,
    };
    assert!(!reconcile(&f, &p, &t, 1, Some(&other)).await.unwrap());
    assert!(!reconcile(&f, &p, &t, 2, Some(&r)).await.unwrap());
    f.0.lock()
        .unwrap()
        .keys
        .get_mut(&format!("host:{HOST}"))
        .unwrap()["frameAncestors"] = json!("*");
    assert!(!reconcile(&f, &p, &t, 1, Some(&r)).await.unwrap());
    assert_eq!(f.0.lock().unwrap().armed, [1]);
}
