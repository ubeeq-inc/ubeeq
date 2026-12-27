//! Redirect history is derived from stable resources and confirmed releases.
//! The previous editable revision alone does not prove a URL was public.
use super::*;
use serde_json::json;

struct Layout {
    resources: IndexMap<String, String>,
    occupied: HashSet<String>,
}
impl Layout {
    fn read(site: &Value) -> Result<Self> {
        let pages = routing(site, false)?;
        let mut occupied: HashSet<String> = pages.values().cloned().collect();
        let mut resources = IndexMap::new();
        // routing() checks page identity and returns routes in page order.
        for ((id, path), page) in pages
            .into_iter()
            .zip(site["pages"].as_array().into_iter().flatten())
        {
            if page["state"] == "ready" {
                resources.insert(format!("page:{id}"), path);
            }
        }
        for gallery in galleries::named_rows(site)? {
            let path = website_named_gallery_path(site, gallery)?;
            occupied.insert(path.clone());
            resources.insert(
                format!("gallery:{}", gallery["id"].as_str().ok_or_else(malformed)?),
                path,
            );
        }
        Ok(Self {
            resources,
            occupied,
        })
    }
}
fn malformed() -> WebsiteError {
    issue(
        "route_collision",
        "Redirect collides with a page or reserved namespace.",
    )
}
fn redirects(site: &Value) -> Result<&[Value]> {
    site["redirects"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(malformed)
}
fn source(row: &Value) -> Result<String> {
    website_path(row["from"].as_str().ok_or_else(malformed)?)
}
fn target(row: &Value) -> Result<Option<String>> {
    let to = row["to"].as_str().ok_or_else(malformed)?;
    to.starts_with('/').then(|| website_path(to)).transpose()
}

fn explicit(
    site: &Value,
    previous: Option<&Value>,
    current: &Layout,
) -> Result<IndexMap<String, Value>> {
    let mut changes = IndexMap::new();
    let mut prior = IndexMap::new();
    if let Some(old) = previous {
        for (id, path) in Layout::read(old)?.resources {
            let next = current.resources.get(&id);
            if next != Some(&path) {
                changes.insert(path, next);
            }
        }
        for row in redirects(old)? {
            prior.insert(source(row)?, &row["to"]);
        }
    }
    let mut result = IndexMap::new();
    for row in redirects(site)? {
        let from = source(row)?;
        if result.contains_key(&from) {
            return Err(issue("route_collision", "Redirect paths must be unique."));
        }
        let mut alias = row.clone();
        if let Some(to) = target(row)? {
            match changes.get(&to) {
                Some(None) if prior.get(&from).copied() == Some(&row["to"]) => continue,
                Some(Some(next)) => alias["to"] = json!(next),
                _ => {}
            }
        }
        if current.occupied.contains(&from) && prior.contains_key(&from) {
            continue;
        }
        alias["from"] = json!(from);
        result.insert(from, alias);
    }
    Ok(result)
}

/// Reconcile the candidate's explicit redirects with its previous saved
/// revision and confirmed public releases, newest first. A re-used path
/// belongs to the latest release where its resource still exists. Supply only
/// authorized records. Run [website_routes] with the returned redirects before
/// saving, including when the site has no publishing history.
pub fn website_historical_redirects(
    site: &Value,
    previous: Option<&Value>,
    published: &[Value],
) -> Result<Vec<Value>> {
    let current = Layout::read(site)?;
    let belongs =
        |other: &Value| other["id"] == site["id"] && other["workspaceId"] == site["workspaceId"];
    if previous.is_some_and(|old| !belongs(old)) {
        return Err(issue(
            "foreign_reference",
            "The previous revision must belong to this website and workspace.",
        ));
    }
    let mut result = explicit(site, previous, &current)?;
    let mut retained = HashSet::new();
    let mut retain = |from: &str, to: &str| {
        if retained.insert(from.to_owned())
            && from != "/"
            && from != to
            && !current.occupied.contains(from)
        {
            result.insert(from.to_owned(), json!({"from":from,"to":to,"status":301}));
        }
    };
    for release in published.iter().filter(|row| belongs(row)) {
        let mut targets = IndexMap::new();
        for (id, from) in Layout::read(release)?.resources {
            if let Some(to) = current.resources.get(&id) {
                retain(&from, to);
                targets.insert(from, to);
            }
        }
        for row in redirects(release)? {
            if let Some(to) = target(row)?.and_then(|path| targets.get(&path)) {
                retain(&source(row)?, to);
            }
        }
    }
    Ok(result.into_values().collect())
}
