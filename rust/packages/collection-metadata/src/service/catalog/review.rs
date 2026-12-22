//! Read-only comparisons for a connected gallery. A review creates no
//! approval, publication, external write or long-lived observation.
use super::*;
use std::collections::BTreeMap;
use ubeeq_profile_content::trim;

/// Return an authorized projection, including only a user-safe error.
/// The host must check account, gallery, Creator and cell ownership.
pub trait ReviewRead: FreshRead {
    fn presentation_job(
        &self,
        account: &Authorized<'_>,
        gallery_id: &str,
        job_id: &str,
    ) -> Result<Option<Value>>;
}

pub struct Review<'a> {
    pub directory: &'a Directory,
    pub collection: &'a Value,
    pub mappings: &'a [Value],
    pub connections: &'a [Value],
    pub actor: &'a str,
    /// Recompute this flag from current membership, never request data.
    pub can_manage: bool,
}
pub struct Target {
    pub account: String,
    pub gallery: String,
    pub title: String,
}

pub fn compare_fields(
    c: &Value,
    conn: Option<&Value>,
    ep: &Value,
    snap: &Value,
    caps: &Value,
) -> Value {
    let native = native_metadata(c);
    let mut out = vec![];
    for field in [Field::Title, Field::Description] {
        let key = field.name();
        let replacement = conn
            .filter(|v| {
                v["fields"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == key))
            })
            .and_then(|v| v["overrides"].get(key));
        let desired = project_value(field, replacement.unwrap_or(&native[key]), ep);
        let cell = &snap["fields"][key];
        let current = if cell["available"] == true {
            &cell["value"]
        } else {
            &Value::Null
        };
        let status = if cell["available"] != true {
            "unavailable"
        } else if field_hash(field, current) == field_hash(field, &desired) {
            "matching"
        } else {
            "different"
        };
        out.push(
            json!({"field":key,"desired":desired,"override":replacement.is_some(),
            "current":current,"status":status,"writable":caps["fields"][key]["writable"]}),
        );
    }
    Value::Array(out)
}

fn destination(conn: &Value) -> bool {
    conn["lifecycle"] != "DETACHED"
        && conn["role"] == "DESTINATION"
        && conn["endpoint"]["kind"] == "platform"
        && conn["endpoint"]["platform"] == "deviantart"
}
impl Review<'_> {
    /// Preserve insertion order. An explicit connection updates an
    /// existing mapping's title without adding a second remote read.
    pub fn targets(&self) -> Result<Vec<Target>> {
        self.directory.collection(self.collection)?;
        if self.actor.is_empty() {
            return Err(denied());
        }
        let mut positions = BTreeMap::new();
        let mut out: Vec<Target> = vec![];
        let mut retain = |account: &str, gallery: &str, title: &str| {
            let key = (account.to_owned(), gallery.to_owned());
            let target = Target {
                account: account.into(),
                gallery: gallery.into(),
                title: title.into(),
            };
            if let Some(&index) = positions.get(&key) {
                out[index] = target
            } else {
                positions.insert(key, out.len());
                out.push(target)
            }
        };
        for mapping in self.mappings {
            if mapping["enabled"] != true
                || mapping["authority"] != "native"
                || mapping["collectionId"] != self.collection["collectionId"]
            {
                continue;
            }
            if !self.directory.in_scope(mapping)
                || mapping
                    .get("creatorId")
                    .is_some_and(|v| *v != self.directory.creator)
            {
                return Err(denied());
            }
            let id = string(&mapping["accountId"])?;
            let remote = string(&mapping["remoteGalleryId"])?;
            let title = self
                .directory
                .account(id)?
                .and_then(|a| {
                    a.galleries
                        .iter()
                        .find(|g| g["externalCollectionExternalId"] == remote)
                })
                .and_then(|g| g["name"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("DeviantArt gallery");
            retain(id, remote, title);
        }
        for conn in self.connections.iter().filter(|v| destination(v)) {
            let ep = &conn["endpoint"];
            if let Some(account) = ep["accountId"].as_str().filter(|s| !s.is_empty()) {
                retain(
                    account,
                    string(&ep["remoteCollectionId"])?,
                    ep["title"].as_str().unwrap_or("DeviantArt gallery"),
                );
            }
        }
        Ok(out)
    }

    /// A single failed target does not fail unrelated comparisons.
    /// Never include transport details or credentials in the result.
    pub fn render(&self, ctx: &mut impl Context, reader: &mut impl ReviewRead) -> Result<Value> {
        let mut results = vec![];
        for item in self.targets()? {
            if self
                .directory
                .account(&item.account)?
                .is_some_and(|a| a.profile["platform"] != "deviantart")
            {
                continue;
            }
            let base = json!({"accountId":item.account,"galleryId":item.gallery,"title":item.title,"platform":"deviantart"});
            let target=self.inspect(ctx,reader,&item,base.clone()).unwrap_or_else(|_|{
                let mut failed=base;
                failed["fields"]=json!([]);
                failed["error"]=json!("This gallery could not be checked. It may be unavailable or the connected account may need attention. Retry before relying on its metadata.");
                failed
            });
            results.push(target)
        }
        Ok(json!({"collectionTitle":self.collection["title"],"targets":results}))
    }

    fn inspect(
        &self,
        ctx: &mut impl Context,
        reader: &mut impl ReviewRead,
        item: &Target,
        mut out: Value,
    ) -> Result<Value> {
        let auth = self.directory.authorize(self.actor, &item.account)?;
        let identity = import::platform_identity("deviantart", auth.remote, &item.gallery);
        let remote = adapter::read_folder(reader, &auth, &item.gallery)?;
        let raw = &remote["rawMetadata"];
        let snapshot = adapter::remote_snapshot(ctx, &identity, raw)?;
        let gallery = unique(auth.account.galleries.iter().filter(|g| {
            g["externalCollectionExternalId"] == item.gallery && g["deletedAt"].is_null()
        }))?
        .unwrap_or(&Value::Null);
        let featured =
            trim(remote["name"].as_str().unwrap_or(&item.title)).eq_ignore_ascii_case("featured");
        let title = &snapshot["fields"]["title"];
        if let Some(value) = title["value"].as_str() {
            out["title"] = json!(value)
        }
        if let Some(user) = auth.username {
            set_optional(
                &mut out,
                "url",
                gallery::url(user, &item.gallery, None).as_deref(),
            );
        }
        out["checkedAt"] = snapshot["observedAt"].clone();
        out["isFeatured"] = json!(featured);
        set_optional(
            &mut out,
            "accessType",
            remote["accessType"]
                .as_str()
                .or_else(|| gallery["accessType"].as_str()),
        );
        if featured {
            out["fields"] = json!([]);
            return Ok(out);
        }
        let conn = self
            .connections
            .iter()
            .find(|row| destination(row) && row["endpoint"]["identity"] == identity);
        let endpoint = json!({"kind":"platform","platform":"deviantart","identity":identity});
        out["fields"] = compare_fields(
            self.collection,
            conn,
            &endpoint,
            &snapshot,
            &platform_capabilities(),
        );
        set_optional(
            &mut out,
            "localGalleryId",
            gallery["externalCollectionId"].as_str(),
        );
        out["canUpdateCover"] =
            json!(self.can_manage && !gallery.is_null() && gallery["syncStatus"] != "missing");
        let mut job = Value::Null;
        if let Some(id) = gallery["presentationJobId"]
            .as_str()
            .filter(|v| !v.is_empty())
            && let Some(record) = reader.presentation_job(&auth, &item.gallery, id)?
        {
            if record["externalSyncJobId"] != id
                || !self.directory.in_scope(&record)
                || record
                    .get("externalAccountId")
                    .is_some_and(|v| *v != item.account)
            {
                return Err(denied());
            }
            job = record;
            out["presentationJob"] = json!({"id":id,"status":job["status"]});
            set_optional(
                &mut out["presentationJob"],
                "error",
                job["errorMessage"].as_str(),
            );
        }
        out["cover"] = gallery::cover(self.collection, gallery, &job, raw);
        Ok(out)
    }
}
