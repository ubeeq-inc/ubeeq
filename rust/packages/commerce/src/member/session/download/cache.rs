//! Disposable private gallery renditions. Hosts must authorize and check
//! current source policy before calling this module and again before delivery.
use super::{PrivateAsset, V, digest, json, safe_id};
use crate::{Error, Result};

pub const MAX_IMAGE: usize = 32 * 1024 * 1024;
const MAX_MANIFEST: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Display,
    Thumbnail,
}
impl Size {
    fn name(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Thumbnail => "thumbnail",
        }
    }
}
pub struct Images {
    pub display: Vec<u8>,
    pub thumbnail: Vec<u8>,
}

/// Only a verified private store may implement this interface. Cap reads
/// before buffering and atomically replace individual disposable objects.
pub trait Storage {
    fn read(&self, key: &str, limit: usize) -> Result<Vec<u8>>;
    fn put(&self, key: &str, mime: &str, bytes: &[u8]) -> Result<()>;
}

fn valid(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_IMAGE && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

/// Change the recipe whenever the encoder, dimensions or transform changes.
/// The manifest is written last. Racing writers or a partial write can cause
/// a miss, but a mismatched image is never returned.
pub fn rendition(
    store: &impl Storage,
    proof: &PrivateAsset,
    recipe: &str,
    size: Size,
    original: impl FnOnce() -> Result<Vec<u8>>,
    render: impl FnOnce(&[u8]) -> Result<Images>,
) -> Result<Vec<u8>> {
    let a = &proof.asset;
    let field = |key: &str| {
        a[key]
            .as_str()
            .filter(|s| safe_id(s))
            .ok_or(Error::InvalidAsset)
    };
    let (tenant, owner, id) = (field("deploymentId")?, field("ownerId")?, field("id")?);
    let hash = field("checksum")?;
    if hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || !a["contentType"]
            .as_str()
            .is_some_and(|s| s.starts_with("image/"))
        || recipe.is_empty()
        || !a["byteLength"].as_u64().is_some_and(|n| n > 0)
    {
        return Err(Error::InvalidAsset);
    }
    let recipe = digest(recipe.as_bytes());
    let fingerprint = digest(
        json!([id, hash, a["byteLength"], recipe])
            .to_string()
            .as_bytes(),
    );
    let prefix = format!("cells/{tenant}/creators/{owner}/uploads/commerce-gallery/{fingerprint}/");
    let manifest = format!("{prefix}manifest.json");
    let key = |name: &str| format!("{prefix}{name}.webp");
    let cached = || -> Option<Vec<u8>> {
        let raw = store.read(&manifest, MAX_MANIFEST).ok()?;
        if raw.len() > MAX_MANIFEST {
            return None;
        }
        let m: V = serde_json::from_slice(&raw).ok()?;
        if m["source"] != hash || m["recipe"] != recipe {
            return None;
        }
        let info = &m[size.name()];
        let n = usize::try_from(info["byteLength"].as_u64()?).ok()?;
        if !(12..=MAX_IMAGE).contains(&n) {
            return None;
        }
        let data = store.read(&key(size.name()), n).ok()?;
        (data.len() == n && valid(&data) && info["checksum"] == digest(&data)).then_some(data)
    };
    if let Some(bytes) = cached() {
        return Ok(bytes);
    }
    let source = original()?;
    proof
        .verify_bytes(&source)
        .map_err(|_| Error::InvalidAsset)?;
    let images = render(&source)?;
    if !valid(&images.display) || !valid(&images.thumbnail) {
        return Err(Error::ImageUnavailable);
    }
    let mut m = json!({"source":hash,"recipe":recipe});
    for (name, data) in [
        ("display", &images.display),
        ("thumbnail", &images.thumbnail),
    ] {
        m[name] = json!({"checksum":digest(data),"byteLength":data.len()});
        store.put(&key(name), "image/webp", data)?;
    }
    store.put(&manifest, "application/json", m.to_string().as_bytes())?;
    Ok(match size {
        Size::Display => images.display,
        Size::Thumbnail => images.thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };
    #[derive(Default)]
    struct Objects(RefCell<HashMap<String, Vec<u8>>>, Cell<bool>);
    impl Storage for Objects {
        fn read(&self, key: &str, limit: usize) -> Result<Vec<u8>> {
            self.0
                .borrow()
                .get(key)
                .filter(|v| v.len() <= limit)
                .cloned()
                .ok_or(Error::Storage)
        }
        fn put(&self, key: &str, _: &str, data: &[u8]) -> Result<()> {
            if self.1.get() && key.ends_with("thumbnail.webp") {
                return Err(Error::Storage);
            }
            self.0.borrow_mut().insert(key.into(), data.to_vec());
            Ok(())
        }
    }
    fn proof() -> PrivateAsset {
        PrivateAsset {
            asset: json!({"deploymentId":"cell","ownerId":"artist","id":"asset","checksum":digest(b"source"),"byteLength":6,"contentType":"image/png"}),
            sources: vec![],
        }
    }
    fn render(_: &[u8]) -> Result<Images> {
        Ok(Images {
            display: b"RIFF1234WEBPd".to_vec(),
            thumbnail: b"RIFF1234WEBPt".to_vec(),
        })
    }
    #[test]
    fn both_sizes_reused_and_corruption_repaired() {
        let store = Objects::default();
        let calls = Cell::new(0);
        let run = |asset: &PrivateAsset, recipe: &str, size| {
            rendition(
                &store,
                asset,
                recipe,
                size,
                || {
                    calls.set(calls.get() + 1);
                    Ok(b"source".to_vec())
                },
                render,
            )
            .unwrap()
        };
        let mut a = proof();
        assert_eq!(run(&a, "v1", Size::Display), b"RIFF1234WEBPd");
        assert_eq!(run(&a, "v1", Size::Thumbnail), b"RIFF1234WEBPt");
        assert_eq!(calls.get(), 1);
        store
            .0
            .borrow_mut()
            .iter_mut()
            .find(|(k, _)| k.ends_with("thumbnail.webp"))
            .unwrap()
            .1[12] = 0;
        assert_eq!(run(&a, "v1", Size::Thumbnail), b"RIFF1234WEBPt");
        run(&a, "v2", Size::Thumbnail);
        a.asset["ownerId"] = json!("another");
        run(&a, "v2", Size::Thumbnail);
        a.asset["deploymentId"] = json!("different");
        run(&a, "v2", Size::Thumbnail);
        assert_eq!(calls.get(), 5);
    }
    #[test]
    fn no_manifest_after_failed_write_or_bad_source() {
        let store = Objects::default();
        assert!(
            rendition(
                &store,
                &proof(),
                "v1",
                Size::Display,
                || Ok(b"broken".to_vec()),
                render
            )
            .is_err()
        );
        assert!(store.0.borrow().is_empty());
        store.1.set(true);
        assert!(
            rendition(
                &store,
                &proof(),
                "v1",
                Size::Display,
                || Ok(b"source".to_vec()),
                render
            )
            .is_err()
        );
        assert!(store.0.borrow().keys().all(|k| k.ends_with("display.webp")));
        store.1.set(false);
        rendition(
            &store,
            &proof(),
            "v1",
            Size::Thumbnail,
            || Ok(b"source".to_vec()),
            render,
        )
        .unwrap();
        assert_eq!(store.0.borrow().len(), 3);
    }
}
