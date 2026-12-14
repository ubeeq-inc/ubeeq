use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::atomic::{AtomicBool, Ordering},
};
use ubeeq_website_hosting::{
    Error,
    sftp::{transport::*, *},
};

struct Local(u16);
impl AuthorizeHost for Local {
    async fn authorize(&self, hostname: &str, port: u16) -> Result<IpAddr, Error> {
        if hostname != "fixture.invalid" || port != self.0 {
            return Err(Error::InvalidTarget);
        }
        Ok(IpAddr::from([127, 0, 0, 1]))
    }
}
#[derive(Default)]
struct Lease(AtomicBool);
impl Journal for Lease {
    async fn arm(&self, _: &Attempt<'_>, _: &str) -> Result<(), Error> {
        assert!(!self.0.swap(true, Ordering::SeqCst));
        Ok(())
    }
    async fn guard(&self) -> Result<(), Error> {
        Ok(())
    }
}

#[tokio::test]
#[ignore = "run via verify-website-hosting-rust.mjs with a loopback SFTP server"]
async fn loopback() {
    let data: serde_json::Value = serde_json::from_reader(std::io::stdin()).unwrap();
    let port = data["port"].as_u64().unwrap() as u16;
    let fingerprint = data["fingerprint"].as_str().unwrap();
    let key = || Credential {
        username: "test",
        private_key: data["key"].as_str().unwrap(),
        passphrase: Some("local-test"),
    };
    let mut remote = String::new();
    for byte in Sha256::digest(
        serde_json::json!(["account", "fixture.invalid", port, "/managed"]).to_string(),
    ) {
        write!(remote, "{byte:02x}").unwrap();
    }
    let mut target = Target {
        account: "account",
        hostname: "fixture.invalid",
        port,
        root: "/managed",
        remote_id: &remote,
        owner: &"a".repeat(64),
        mode: Mode::Pointer,
        active_release: None,
        staging_protected: true,
        retained_assets_mapping: true,
    };
    assert!(matches!(
        connect(&target, fingerprint, key(), &Local(0)).await,
        Err(Error::InvalidTarget)
    ));
    let wrong = format!("SHA256:{}", "A".repeat(43));
    assert!(connect(&target, &wrong, key(), &Local(port)).await.is_err());
    let c = connect(&target, fingerprint, key(), &Local(port))
        .await
        .unwrap();
    assert_eq!(
        c.stat("/managed/../escape").await,
        Err(Error::InvalidTarget)
    );
    assert_eq!(c.stat("/unmanaged/file").await, Err(Error::InvalidTarget));
    assert_eq!(c.stat("/managed/denied").await, Err(Error::Unknown));
    assert_eq!(
        c.read("/managed/ubeeq-owner.txt", 1).await,
        Err(Error::InvalidResponse)
    );
    c.validate(&target, &Lease::default(), "fresh")
        .await
        .unwrap();
    let marker = "b".repeat(64);
    let files = BTreeMap::from([
        ("index.html".to_owned(), vec![1; 70001]),
        (
            "ubeeq-release.json".into(),
            serde_json::json!({"release":marker})
                .to_string()
                .into_bytes(),
        ),
    ]);
    let artifact = Artifact {
        digest: &"d".repeat(64),
        marker: &marker,
        files: &files,
    };
    let a = Attempt {
        id: "publish",
        generation: 1,
        managed: &[],
    };
    publish(&c, &Lease::default(), &target, &a, &artifact)
        .await
        .unwrap();
    assert!(reconcile(&c, &target, &a, Some(&artifact)).await.unwrap());
    target.active_release = Some(artifact.digest);
    let remove = Attempt {
        id: "remove",
        generation: 2,
        managed: &[],
    };
    unpublish(&c, &Lease::default(), &target, &remove)
        .await
        .unwrap();
    assert!(reconcile(&c, &target, &remove, None).await.unwrap());
    c.close().await.unwrap();

    // Older servers can support in-place writes but cannot replace a pointer.
    assert!(matches!(
        connect(&target, fingerprint, key(), &Local(port)).await,
        Err(Error::Rejected)
    ));
    target.mode = Mode::InPlace;
    target.active_release = None;
    let c = connect(&target, fingerprint, key(), &Local(port))
        .await
        .unwrap();
    assert!(!c.atomic_replace());
    let managed = ["index.html".to_string(), "ubeeq-release.json".to_string()];
    let a = Attempt {
        id: "replace",
        generation: 3,
        managed: &managed,
    };
    publish(&c, &Lease::default(), &target, &a, &artifact)
        .await
        .unwrap();
    assert!(reconcile(&c, &target, &a, Some(&artifact)).await.unwrap());
    let removal = Attempt {
        id: "take-down",
        generation: 4,
        managed: &managed,
    };
    unpublish(&c, &Lease::default(), &target, &removal)
        .await
        .unwrap();
    assert!(reconcile(&c, &target, &removal, None).await.unwrap());
    c.close().await.unwrap();
}
