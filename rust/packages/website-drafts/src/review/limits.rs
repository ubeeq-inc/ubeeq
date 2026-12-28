//! Bound the source projection and reject metadata that cannot be published
//! in this snapshot. Only trusted rendition adapters can attest public bytes.
use super::*;
use ubeeq_website_routes::website_external_url;
const QUOTA: ReviewError = ReviewError("quota_exceeded");
const MAIL: ReviewError = ReviewError("invalid_mailing_list");
const CREATORS: ReviewError = ReviewError("invalid_contributors");
fn bounded(v: &Value, limit: usize) -> bool {
    v.as_str()
        .is_some_and(|s| s.encode_utf16().count() <= limit)
}
fn mailing(value: &Value) -> Result<()> {
    for field in ["signupUrl", "submitUrl"] {
        website_external_url(key(&value[field])?, false).map_err(|_| ReviewError("invalid_url"))?;
    }
    if !bounded(&value["consentText"], 2000)
        || !value["offers"].as_array().is_some_and(|v| {
            v.len() <= 20
                && v.iter().all(|o| {
                    bounded(&o["id"], 200) && key(&o["id"]).is_ok() && bounded(&o["title"], 200)
                })
        })
    {
        return Err(MAIL);
    }
    Ok(())
}
fn contributors(site: &Value, identities: &Value) -> Result<()> {
    let mut seen = BTreeSet::new();
    let allowed = site["contributingCreatorIds"].as_array();
    let creators = identities
        .as_array()
        .filter(|v| v.len() <= 51)
        .ok_or(CREATORS)?;
    for row in creators {
        if key(&row["title"]).is_err()
            || !bounded(&row["title"], 500)
            || !seen.insert(key(&row["id"]).map_err(|_| CREATORS)?)
            || (row["id"] != site["creatorIdentityId"]
                && !allowed.is_some_and(|ids| ids.contains(&row["id"])))
        {
            return Err(CREATORS);
        }
    }
    Ok(())
}
pub(super) fn check(snapshot: &Value, limits: &Value, sizes: &BTreeMap<String, u64>) -> Result<()> {
    if snapshot["apiVersion"] != "1" {
        return Err(ReviewError("unsupported_schema"));
    }
    if snapshot
        .get("copyrightYear")
        .is_some_and(|y| !y.as_u64().is_some_and(|n| (1..=9999).contains(&n)))
    {
        return Err(ReviewError("invalid_year"));
    }
    let limit = |name: &str| version(&limits[name]).map_err(|_| ReviewError("invalid_limits"));
    let (pages, count, mut remaining) =
        (limit("maxPages")?, limit("maxAssets")?, limit("maxBytes")?);
    let site = &snapshot["website"];
    let galleries = rows(snapshot, "galleries")?;
    let assets = rows(snapshot, "assets")?;
    rows(snapshot, "mappings")?;
    if galleries.len() > 1000
        || rows(site, "pages")?.len() as u64 > pages
        || assets.len() as u64 > count
    {
        return Err(QUOTA);
    }
    if let Some(identities) = snapshot.get("creatorIdentities") {
        contributors(site, identities)?;
    }
    if let Some(sub) = snapshot.get("mailingList") {
        mailing(sub)?;
    }
    let links = json!({});
    for value in [site, snapshot.get("namedGalleryLinks").unwrap_or(&links)]
        .into_iter()
        .chain(rows(snapshot, "documents")?)
        .chain(galleries)
    {
        let bytes = ubeeq_runtime_contracts::identity::serialized_len(value) as u64;
        remaining = remaining.checked_sub(bytes).ok_or(QUOTA)?;
    }
    let mut seen = BTreeSet::new();
    let mut bundled = 0;
    for asset in assets {
        let id = key(&asset["id"])?;
        if !seen.insert(id)
            || asset.get("bytes").is_some()
            || asset["approvedPublic"] != true
            || asset["metadataStripped"] != true
        {
            return Err(ReviewError("invalid_asset"));
        }
        if let Some(address) = asset.get("publicUrl") {
            website_external_url(key(address)?, false).map_err(|_| ReviewError("invalid_url"))?;
        }
        if let Some(len) = sizes.get(id) {
            remaining = remaining.checked_sub(*len).ok_or(QUOTA)?;
            bundled += 1;
        } else if site["mediaMode"] != "linked" || asset.get("publicUrl").is_none() {
            return Err(ReviewError("invalid_asset"));
        }
    }
    if bundled != sizes.len() {
        return Err(ReviewError("invalid_asset"));
    }
    Ok(())
}
