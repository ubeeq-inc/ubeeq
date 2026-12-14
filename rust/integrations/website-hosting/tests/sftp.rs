use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};
use ubeeq_website_hosting::{Error, probe, sftp::*};

const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RELEASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MARKER: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const REMOTE: &str = "9e80241bb8248ac22cd0c48bdb11c3706ce40f44beacd8381503e65e45aadc71";
fn site(mode: Mode) -> Target<'static> {
    Target {
        account: "account",
        hostname: "sftp.example",
        port: 22,
        root: "/managed",
        remote_id: REMOTE,
        owner: OWNER,
        mode,
        active_release: None,
        staging_protected: true,
        retained_assets_mapping: true,
    }
}
fn files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("index.html".into(), b"home".to_vec()),
        ("about/index.html".into(), b"about".to_vec()),
        (format!("assets/{MARKER}.jpg"), b"image".to_vec()),
        (
            "ubeeq-release.json".into(),
            json!({"release":MARKER}).to_string().into_bytes(),
        ),
    ])
}
fn artifact(files: &BTreeMap<String, Vec<u8>>) -> Artifact<'_> {
    Artifact {
        digest: RELEASE,
        marker: MARKER,
        files,
    }
}
fn attempt(managed: &[String]) -> Attempt<'_> {
    Attempt {
        id: "attempt",
        generation: 2,
        managed,
    }
}
#[derive(Clone)]
enum Entry {
    File(Vec<u8>),
    Directory,
    Link(String),
}
struct Remote {
    entries: Mutex<BTreeMap<String, Entry>>,
    writes: Mutex<Vec<String>>,
    lose_rename: AtomicBool,
}
impl Remote {
    fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::from([
                ("/managed".into(), Entry::Directory),
                (
                    "/managed/ubeeq-owner.txt".into(),
                    Entry::File(OWNER.as_bytes().to_vec()),
                ),
                ("/managed/local.txt".into(), Entry::File(b"keep".to_vec())),
            ])),
            writes: Mutex::default(),
            lose_rename: false.into(),
        }
    }
    fn snapshot(&self) -> Value {
        let mut out = json!({});
        for (path, entry) in self.entries.lock().unwrap().iter() {
            out[path] = match entry {
                Entry::File(b) => json!(String::from_utf8(b.clone()).unwrap()),
                Entry::Link(p) => json!({"link":p}),
                Entry::Directory => Value::Null,
            }
        }
        out
    }
}
impl Session for Remote {
    async fn stat(&self, p: &str) -> Result<Option<Kind>, Error> {
        Ok(self.entries.lock().unwrap().get(p).map(|e| match e {
            Entry::File(_) => Kind::File,
            Entry::Directory => Kind::Directory,
            Entry::Link(_) => Kind::Link,
        }))
    }
    async fn read(&self, p: &str, limit: usize) -> Result<Vec<u8>, Error> {
        match self.entries.lock().unwrap().get(p) {
            Some(Entry::File(b)) if b.len() <= limit => Ok(b.clone()),
            _ => Err(Error::InvalidResponse),
        }
    }
    async fn readlink(&self, p: &str) -> Result<String, Error> {
        match self.entries.lock().unwrap().get(p) {
            Some(Entry::Link(l)) => Ok(l.clone()),
            _ => Err(Error::InvalidTarget),
        }
    }
    async fn realpath(&self, p: &str) -> Result<String, Error> {
        Ok(p.to_owned())
    }
    async fn empty(&self, p: &str) -> Result<bool, Error> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with(&format!("{p}/"))))
    }
    async fn apply(&self, c: Change<'_>) -> Result<(), Error> {
        let mut map = self.entries.lock().unwrap();
        let (path, entry) = match c {
            Change::Mkdir(p) => (p, Some(Entry::Directory)),
            Change::Link(link, p) => (p, Some(Entry::Link(link.into()))),
            Change::Create(p, b) => (p, Some(Entry::File(b.to_vec()))),
            Change::Remove(p) => {
                assert!(matches!(map.remove(p), Some(Entry::File(_))));
                (p, None)
            }
            Change::Rename { from, to, replace } => {
                if !replace && map.contains_key(to) {
                    return Err(Error::Drift);
                }
                let v = map.remove(from).unwrap();
                map.insert(to.into(), v);
                if self.lose_rename.swap(false, SeqCst) {
                    return Err(Error::Unknown);
                }
                (to, None)
            }
        };
        self.writes.lock().unwrap().push(path.into());
        if let Some(e) = entry {
            assert!(map.insert(path.into(), e).is_none())
        }
        Ok(())
    }
}
#[derive(Default)]
struct Lease {
    armed: AtomicBool,
    revoked: AtomicBool,
}
impl Journal for Lease {
    async fn guard(&self) -> Result<(), Error> {
        if self.revoked.load(SeqCst) {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    async fn arm(&self, _: &Attempt<'_>, _: &str) -> Result<(), Error> {
        self.guard().await?;
        if self.armed.swap(true, SeqCst) {
            return Err(Error::Fenced);
        }
        Ok(())
    }
}
async fn lifecycle(mode: Mode) -> Value {
    let mut t = site(mode);
    let s = Remote::new();
    let files = files();
    let r = artifact(&files);
    let j = Lease::default();
    publish(&s, &j, &t, &attempt(&[]), &r).await.unwrap();
    assert!(j.armed.load(SeqCst));
    let published = s.snapshot();
    assert!(reconcile(&s, &t, &attempt(&[]), Some(&r)).await.unwrap());
    if mode == Mode::InPlace {
        assert_eq!(
            s.writes.lock().unwrap().last().unwrap(),
            "/managed/ubeeq-release.json"
        )
    }
    t.active_release = Some(RELEASE);
    let managed = files.keys().cloned().collect::<Vec<_>>();
    let a = attempt(&managed);
    unpublish(&s, &Lease::default(), &t, &a).await.unwrap();
    let removed = s.snapshot();
    assert_eq!(removed["/managed/local.txt"], "keep");
    assert_eq!(removed["/managed/ubeeq-owner.txt"], OWNER);
    assert!(reconcile(&s, &t, &a, None).await.unwrap());
    assert_eq!(s.snapshot(), removed);
    json!({"published":published,"removed":removed})
}
#[tokio::test]
async fn publication_and_removal_preserve_ownership() {
    for mode in [Mode::Pointer, Mode::InPlace] {
        lifecycle(mode).await;
    }
}
#[tokio::test]
#[ignore = "run via verify-website-hosting-rust.mjs"]
async fn node_sftp_contract() {
    let node: Value = serde_json::from_str(&std::env::var("SFTP_WIRE").unwrap()).unwrap();
    assert_eq!(lifecycle(Mode::Pointer).await, node["pointer"]);
    assert_eq!(lifecycle(Mode::InPlace).await, node["in_place"]);
}
#[tokio::test]
async fn recover_rename_without_writing_or_confirming_wrong_generation() {
    let s = Remote::new();
    let t = site(Mode::Pointer);
    let j = Lease::default();
    let a = attempt(&[]);
    s.lose_rename.store(true, SeqCst);
    assert_eq!(unpublish(&s, &j, &t, &a).await, Err(Error::Unknown));
    let before = s.snapshot();
    assert!(reconcile(&s, &t, &a, None).await.unwrap());
    assert!(
        !reconcile(&s, &t, &Attempt { generation: 3, ..a }, None)
            .await
            .unwrap()
    );
    assert_eq!(s.snapshot(), before);
}
#[tokio::test]
async fn never_traverse_links_or_remove_control_files() {
    for path in [
        "../escape",
        "ubeeq-owner.txt",
        "current",
        "releases/abc",
        "a/../b",
        "a\\b",
        "folder/file",
    ] {
        let s = Remote::new();
        s.entries
            .lock()
            .unwrap()
            .insert("/managed/folder".into(), Entry::Link("/outside".into()));
        let t = site(Mode::InPlace);
        let before = s.snapshot();
        let names = [path.to_owned()];
        let a = attempt(&names);
        assert!(unpublish(&s, &Lease::default(), &t, &a).await.is_err());
        assert!(reconcile(&s, &t, &a, None).await.is_err());
        assert_eq!(s.snapshot(), before);
    }
}
#[tokio::test]
async fn fence_revoked_writer_wrong_owner_and_drifted_pointer() {
    let s = Remote::new();
    let j = Lease::default();
    let mut t = site(Mode::Pointer);
    j.revoked.store(true, SeqCst);
    let files = files();
    let r = artifact(&files);
    let a = attempt(&[]);
    assert_eq!(publish(&s, &j, &t, &a, &r).await, Err(Error::Fenced));
    j.revoked.store(false, SeqCst);
    t.owner = MARKER;
    assert_eq!(publish(&s, &j, &t, &a, &r).await, Err(Error::InvalidTarget));
    t.owner = OWNER;
    t.active_release = Some(RELEASE);
    assert_eq!(unpublish(&s, &j, &t, &a).await, Err(Error::Drift));
    assert!(s.writes.lock().unwrap().is_empty());
}
struct Public(u16);
impl probe::PublicReader for Public {
    async fn marker(&self, url: &reqwest::Url) -> Result<(u16, Vec<u8>), Error> {
        assert_eq!(url.as_str(), "https://example.test/path/ubeeq-release.json");
        Ok((self.0, vec![]))
    }
    async fn head(&self, _: &reqwest::Url) -> Result<(u16, String), Error> {
        panic!()
    }
}
#[tokio::test]
async fn removal_requires_public_absence() {
    for code in [200, 301, 403, 404, 410, 500] {
        let evidence = probe::verify_removed(&Public(code), "https://example.test/path/")
            .await
            .unwrap();
        assert_eq!(evidence.confirmed(), matches!(code, 404 | 410));
    }
}

#[tokio::test]
async fn partial_stage_resumes_and_drift_blocks_verification() {
    let s = Remote::new();
    let t = site(Mode::Pointer);
    let files = files();
    let r = artifact(&files);
    let a = attempt(&[]);
    let root = format!("/managed/releases/{RELEASE}");
    {
        let mut rows = s.entries.lock().unwrap();
        rows.insert("/managed/releases".into(), Entry::Directory);
        rows.insert(root.clone(), Entry::Directory);
        rows.insert(format!("{root}/index.html"), Entry::File(b"home".to_vec()));
    }
    publish(&s, &Lease::default(), &t, &a, &r).await.unwrap();
    assert!(
        !s.writes
            .lock()
            .unwrap()
            .contains(&format!("{root}/index.html"))
    );
    s.entries.lock().unwrap().insert(
        format!("/managed/assets/{MARKER}.jpg"),
        Entry::File(b"drift".to_vec()),
    );
    assert!(!reconcile(&s, &t, &a, Some(&r)).await.unwrap());
    s.entries
        .lock()
        .unwrap()
        .insert("/managed/releases".into(), Entry::Link("/outside".into()));
    assert_eq!(
        reconcile(&s, &t, &a, Some(&r)).await,
        Err(Error::InvalidTarget)
    );
}

#[tokio::test]
async fn in_place_removes_only_stale_managed_pages_and_preserves_retained_assets() {
    let s = Remote::new();
    let t = site(Mode::InPlace);
    let old = format!("assets/{OWNER}.png");
    let names = vec![old.clone(), "stale.html".into()];
    {
        let mut rows = s.entries.lock().unwrap();
        rows.insert("/managed/assets".into(), Entry::Directory);
        rows.insert(format!("/managed/{old}"), Entry::File(b"keep".to_vec()));
        rows.insert("/managed/stale.html".into(), Entry::File(b"old".to_vec()));
        rows.insert("/managed/index.html".into(), Entry::File(b"old".to_vec()));
    }
    publish(
        &s,
        &Lease::default(),
        &t,
        &attempt(&names),
        &artifact(&files()),
    )
    .await
    .unwrap();
    let snapshot = s.snapshot();
    assert_eq!(snapshot["/managed/index.html"], "home");
    assert_eq!(snapshot[format!("/managed/{old}")], "keep");
    assert!(snapshot.get("/managed/stale.html").is_none());
    assert_eq!(snapshot["/managed/local.txt"], "keep");
}
