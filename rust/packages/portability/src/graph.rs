use super::*;
use Resource::*;

#[derive(Default)]
struct Inventory<'a> {
    known: BTreeSet<(Resource, &'a str)>,
    ordered: BTreeMap<Resource, Vec<String>>,
}
impl<'a> Inventory<'a> {
    fn add(&mut self, kind: Resource, key: &'a str) -> Result<()> {
        if !self.known.insert((kind, key)) {
            return Err(Error::Duplicate);
        }
        self.ordered.entry(kind).or_default().push(key.to_owned());
        Ok(())
    }
    fn has(&self, kind: Resource, key: &str) -> bool {
        self.known.contains(&(kind, key))
    }
}
struct Source<'a> {
    tenant: &'a str,
    creator: &'a str,
}
impl Source<'_> {
    fn owned(&self, row: &Value) -> Result<()> {
        if row["creatorId"] != self.creator || row["tenantId"] != self.tenant {
            return Err(Error::ForeignRecord);
        }
        Ok(())
    }
    fn related(&self, row: &Value) -> Result<()> {
        if ["tenantId", "instanceId"]
            .iter()
            .any(|k| row.get(*k).is_some_and(|v| v != self.tenant))
            || row.get("creatorId").is_some_and(|v| v != self.creator)
        {
            return Err(Error::ForeignRecord);
        }
        Ok(())
    }
}
fn identity<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a str> {
    let mut values = keys.iter().filter_map(|k| v.get(*k));
    let first = id(values.next().ok_or(Error::InvalidManifest)?)?;
    if values.any(|v| v != first) {
        return Err(Error::Relationship);
    }
    Ok(first)
}
fn position(positions: &mut BTreeSet<u64>, row: &Value) -> Result<()> {
    let n = row["position"]
        .as_u64()
        .filter(|v| *v <= 9_007_199_254_740_991)
        .ok_or(Error::Relationship)?;
    if !positions.insert(n) {
        return Err(Error::Duplicate);
    }
    Ok(())
}

// The original optional-ID checks treat null, false, zero and the empty
// string as absence. Every truthy value must resolve to a known asset.
fn selected(value: &&Value) -> bool {
    !value.is_null() && *value != "" && *value != false && *value != 0
}

fn assets<'a>(
    entry: &'a Value,
    source: &Source<'_>,
    inventory: &mut Inventory<'a>,
    records: &mut BTreeMap<&'a str, &'a Value>,
) -> Result<()> {
    let work = &entry["work"];
    let mut attached = BTreeSet::new();
    let mut positions = BTreeSet::new();
    for asset in array(entry, "assets")? {
        source.owned(asset)?;
        let key = id(&asset["assetId"])?;
        if !attached.insert(key) {
            return Err(Error::Duplicate);
        }
        if let Some(prior) = records.get(key) {
            // Only the per-Work attachment may differ. Structure validation
            // normalized number representations before the comparison.
            let fields = |row: &Value| {
                row.as_object()
                    .map(|v| v.len() - usize::from(v.contains_key("attachment")))
            };
            if fields(prior) != fields(asset)
                || !asset.as_object().is_some_and(|m| {
                    m.iter()
                        .all(|(key, v)| key == "attachment" || prior.get(key) == Some(v))
                })
            {
                return Err(Error::Relationship);
            }
        } else {
            inventory.add(Asset, key)?;
            records.insert(key, asset);
        }
        if let Some(a) = asset.get("attachment") {
            if a["assetId"] != key || a["workId"] != work["workId"] {
                return Err(Error::Relationship);
            }
            position(&mut positions, a)?;
        }
    }
    if let Some(primary) = work.get("primaryAssetId").filter(selected)
        && !primary.as_str().is_some_and(|s| attached.contains(s))
    {
        return Err(Error::Relationship);
    }
    let refs = ubeeq_content_workflows::content_asset_references(&work["body"], &work["media"])
        .map_err(|_| Error::Budget)?;
    if !refs.is_subset(&attached) {
        return Err(Error::Relationship);
    }
    Ok(())
}

fn files<'a>(rows: &'a [Value], source: &Source<'_>, inventory: &mut Inventory<'a>) -> Result<()> {
    for file in rows {
        if file["creatorId"] != source.creator
            || file.get("tenantId").is_some_and(|v| v != source.tenant)
        {
            return Err(Error::ForeignRecord);
        }
        inventory.add(SourceFile, id(&file["fileId"])?)?;
        if [
            "sourceKind",
            "mimeType",
            "storageKey",
            "createdAt",
            "updatedAt",
        ]
        .iter()
        .any(|k| file[*k].as_str().is_none_or(|s| trim(s).is_empty()))
            || file
                .get("sizeBytes")
                .is_some_and(|n| n.as_f64().is_none_or(|v| v < 0.0))
        {
            return Err(Error::InvalidManifest);
        }
    }
    Ok(())
}
pub(super) fn credentials(row: &Value) -> Result<()> {
    match row {
        Value::Array(a) => a.iter().try_for_each(credentials),
        Value::Object(m) => m.iter().try_for_each(|(k, v)| {
            if matches!(
                k.as_str(),
                "accessToken"
                    | "refreshToken"
                    | "password"
                    | "clientSecret"
                    | "credentialReference"
                    | "credentials"
            ) {
                Err(Error::Credentials)
            } else {
                credentials(v)
            }
        }),
        _ => Ok(()),
    }
}

pub(super) fn validate(manifest: Value, announcement: impl Fn(&Value) -> bool) -> Result<Parsed> {
    if manifest["schema"] != SCHEMA
        || manifest["schemaVersion"] != 1
        || manifest["generatedAt"]
            .as_str()
            .and_then(|t| ubeeq_ecmascript_date::parse(t, &ubeeq_ecmascript_date::Utc))
            .is_none()
    {
        return Err(Error::InvalidManifest);
    }
    let creator = &manifest["creator"];
    id(&manifest["source"]["product"])?;
    let source = Source {
        tenant: id(&manifest["source"]["tenantId"])?,
        creator: identity(creator, &["creatorId", "id"])?,
    };
    source.related(creator)?;
    let mut inventory = Inventory::default();
    files(optional(&manifest, "sourceFiles")?, &source, &mut inventory)?;
    let works = array(&manifest, "works")?;
    let mut records = BTreeMap::new();
    for item in works {
        let row = &item["work"];
        source.owned(row)?;
        let work = id(&row["workId"])?;
        inventory.add(Work, work)?;
        assets(item, &source, &mut inventory, &mut records)?;
        for (field, kind, name) in [
            ("publications", Publication, "publicationId"),
            (
                "publicationIntents",
                PublicationIntent,
                "publicationIntentId",
            ),
        ] {
            for r in optional(item, field)? {
                inventory.add(kind, identity(r, &["id", name])?)?;
                if r["workId"] != work {
                    return Err(Error::Relationship);
                }
                source.related(r)?;
            }
        }
    }
    for asset in optional(&manifest, "retainedAssets")? {
        source.owned(asset)?;
        inventory.add(Asset, id(&asset["assetId"])?)?;
    }
    for entry in array(&manifest, "collections")? {
        let collection = &entry["collection"];
        source.owned(collection)?;
        let key = id(&collection["collectionId"])?;
        inventory.add(Collection, key)?;
        let mut members = BTreeSet::new();
        let mut positions = BTreeSet::new();
        for member in array(entry, "works")? {
            let work = id(&member["workId"])?;
            if !members.insert(work)
                || !inventory.has(Work, work)
                || member.get("collectionId").is_some_and(|v| v != key)
            {
                return Err(Error::Relationship);
            }
            position(&mut positions, member)?;
        }
        if let Some(key) = collection.get("coverAssetId").filter(selected)
            && !key.as_str().is_some_and(|s| inventory.has(Asset, s))
        {
            return Err(Error::Relationship);
        }
    }
    for account in array(&manifest, "integrationAccounts")? {
        inventory.add(
            IntegrationAccount,
            identity(
                account,
                &["id", "integrationAccountId", "externalAccountId"],
            )?,
        )?;
        source.related(account)?;
        if account
            .get("creatorIdentityId")
            .is_some_and(|s| s != source.creator)
        {
            return Err(Error::ForeignRecord);
        }
        credentials(account)?;
    }
    if let Some(v) = manifest.get("contentPreparations") {
        ubeeq_content_workflows::Scope::new(source.tenant, source.creator)
            .and_then(|scope| {
                scope.check_archive(
                    v,
                    |kind, key| inventory.has(if kind == "work" { Work } else { Collection }, key),
                    announcement,
                )
            })
            .map_err(|_| Error::Preparation)?;
    }
    Ok(Parsed {
        tenant: source.tenant.to_owned(),
        creator: source.creator.to_owned(),
        ids: inventory.ordered,
        manifest,
    })
}
