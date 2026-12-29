//! Loopback only. Exercise the typed SDK through the real recovery boundary.
//! The repository double records the exact journal and accounting events.
//! It cannot be linked into the storage adapter.
use aws_sdk_s3::{
    Client,
    config::{BehaviorVersion, Credentials, Region, retry::RetryConfig},
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    io::{self, Read},
};
use ubeeq_aws_storage::originals::OriginalStorage;
use ubeeq_source_uploads::{
    Error, Originals, OwnedAssetVersion, Removal, Result, Scope, Seal, Session, UploadStore,
    purge_cancelled, recover,
};

struct Fixture<'a> {
    storage: OriginalStorage<'a>,
    row: RefCell<Value>,
    file: Value,
    credited: Cell<u64>,
}

impl UploadStore for Fixture<'_> {
    async fn upload(&self, _: Scope<'_>, id: &str) -> Result<Option<Value>> {
        let row = self.row.borrow();
        Ok((row["id"] == id).then(|| row.clone()))
    }
    async fn file(&self, _: Scope<'_>, id: &str) -> Result<Option<Value>> {
        Ok((self.file["fileId"] == id).then(|| self.file.clone()))
    }
    async fn replace(
        &self,
        expected: &Session<'_>,
        next: &Value,
        source: Option<&Value>,
    ) -> Result<()> {
        let mut row = self.row.borrow_mut();
        if source.is_some_and(|f| f != &self.file) || expected.record() != &*row {
            return Err(Error::Conflict);
        }
        row["revision"] = json!(row["revision"].as_u64().ok_or(Error::InvalidRecord)? + 1);
        row["value"] = next.clone();
        Session::read(expected.scope(), &row)?;
        Ok(())
    }
    async fn complete(&self, s: &Session<'_>, object: &Value) -> Result<()> {
        self.replace(s, s.retain(object)?.journal(), None).await
    }
    async fn closed(&self, s: &Session<'_>, seal: &Value) -> Result<()> {
        self.replace(s, s.close_with(seal)?.journal(), None).await
    }
    async fn settle(&self, s: &Session<'_>, input: &Value) -> Result<()> {
        if s.durable_intent()?.input() != input {
            return Err(Error::InvalidRecord);
        }
        Ok(())
    }
    async fn settle_removal(&self, s: &Session<'_>, input: &Value) -> Result<()> {
        if input != &s.removal_accounting()? || self.credited.get() != 0 {
            return Err(Error::Conflict);
        }
        self.credited.set(
            input["storageBytesRemoved"]
                .as_u64()
                .ok_or(Error::InvalidRecord)?,
        );
        Ok(())
    }
}

impl Originals for Fixture<'_> {
    async fn recover_completion(&self, s: &Session<'_>) -> Result<Option<Value>> {
        self.storage.recover_completion(s).await
    }
    async fn seal(&self, s: &Session<'_>) -> Result<Seal> {
        self.storage.seal(s).await
    }
    async fn remove_owned(&self, target: &Removal) -> Result<Value> {
        self.storage.remove_owned(target).await
    }
}

// Exercise the private command binding without ever returning a provider
// URL, signed request, authorization header or raw SDK diagnostics.
async fn command(storage: &OriginalStorage<'_>, scope: Scope<'_>, input: &Value) -> Result<Value> {
    let at = time::OffsetDateTime::from_unix_timestamp(1_699_999_900)
        .map_err(|_| Error::InvalidRecord)?;
    let upload = storage.issue("file", &input["request"], at).await?;
    let part = &upload["parts"][0];
    let url = part["url"].as_str().ok_or(Error::InvalidRecord)?;
    if !url.starts_with("http://127.0.0.1:")
        || !url.contains("X-Amz-Expires=700")
        || !url.contains("X-Amz-Signature=")
        || part["headers"]["if-none-match"] != "*"
        || part["headers"]["x-amz-meta-scope"] != "private"
        || part["headers"]["x-amz-checksum-sha256"].as_str().is_none()
    {
        return Err(Error::Conflict);
    }
    let mut journal = input["journal"].clone();
    journal["value"]["provider"] = upload;
    let issuing = Session::read(scope, &journal)?;
    let completed = storage.finish_provider(&issuing).await?;
    let write = issuing.retain(&completed)?;
    journal["value"] = write.journal().clone();
    journal["value"]["phase"] = json!("completed");
    if input["otherVersion"] == true {
        journal["value"]["completedObject"]["versionId"] = json!("other");
    }
    storage
        .read_version(&Session::read(scope, &journal)?)
        .await?
        .ok_or(Error::Conflict)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let c: Value = serde_json::from_str(&input)?;
    let port = c["port"]
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|v| *v > 0)
        .ok_or("port")?;
    let scope = Scope {
        instance: "instance",
        tenant: "tenant",
        creator: "creator",
        cell: "cell",
        region: "ca-central-1",
        bucket: "private-originals",
    };
    let config = aws_sdk_s3::config::Builder::new()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(scope.region))
        .credentials_provider(Credentials::new(
            "FIXTURE", "FIXTURE", None, None, "fixture",
        ))
        .endpoint_url(format!("http://127.0.0.1:{port}"))
        .force_path_style(true)
        .retry_config(RetryConfig::standard().with_max_attempts(1))
        .build();
    let client = Client::from_conf(config);
    let bound = if c["wrongTenant"] == true {
        Scope {
            tenant: "foreign",
            ..scope
        }
    } else {
        scope
    };
    let storage = OriginalStorage::new(
        &client,
        bound,
        Some(if c["wrongPrefix"] == true {
            "cells/foreign"
        } else {
            "cells/cell"
        }),
    )
    .map_err(|_| "storage")?;
    if c["mode"] == "asset" {
        let result: Result<Value> = async {
            let key = "cells/cell/creators/creator/previews/asset-1";
            let target = OwnedAssetVersion::bind(scope, key, &c["request"])?;
            let absent = storage.remove_owned_asset(&target).await?;
            Ok(absent.proof().clone())
        }
        .await;
        println!(
            "{}",
            json!({"ok":result.is_ok(),"proof":result.ok(),"credited":0})
        );
        return Ok(());
    }
    if c["mode"] == "command" {
        let result = command(&storage, scope, &c).await;
        println!("{}", json!({"ok":result.is_ok(),"receipt":result.ok()}));
        return Ok(());
    }
    let host = Fixture {
        storage,
        row: RefCell::new(c["journal"].clone()),
        file: c["file"].clone(),
        credited: Cell::new(0),
    };
    let at = || 1_700_000_000_000;
    let result = if c["mode"] == "recover" {
        recover(&host, scope, "file", &at).await.map(|_| ())
    } else {
        purge_cancelled(&host, scope, "file", &at).await.map(|_| ())
    };
    let row = host.row.borrow();
    let v = &row["value"];
    let intent = Session::read(scope, &row)
        .ok()
        .and_then(|s| s.durable_intent().ok())
        .map(|i| i.pending().clone());
    // No upload URL, token or SDK error leaves the process.
    println!(
        "{}",
        json!({"ok":result.is_ok(),"phase":v["phase"],"receipt":v["completedObject"],
        "intent":intent,"seal":v["seal"],"proof":v["removal"]["proof"],"credited":host.credited.get()})
    );
    Ok(())
}
