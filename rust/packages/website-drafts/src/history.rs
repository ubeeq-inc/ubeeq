use super::*;
use regex::Regex;
use routes::{Index, path};
use std::sync::LazyLock;

static GALLERY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/galleries/collections/[^/]+/(?:[^/]+/)?$").unwrap());
static UPDATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/updates/[^/]+/$").unwrap());

fn validate(index: &Index, redirect: &Value) -> Result<()> {
    let from = path(string(&redirect["from"])?)?;
    if from == "/"
        || index.occupied.contains(&from)
        || ["/assets/", "/page/", "/embed/"]
            .iter()
            .any(|p| from.starts_with(p))
        || from.starts_with("/galleries/") && !GALLERY.is_match(&from)
        || from.starts_with("/updates/") && !UPDATE.is_match(&from)
        || !matches!(redirect["status"].as_u64(), Some(301 | 308))
    {
        return Err(Error::Redirect);
    }
    let to = text(&redirect["to"])?;
    if to.starts_with('/') {
        let to = path(to)?;
        if from == to || !index.targets.contains(&to) {
            return Err(Error::Redirect);
        }
    } else {
        links::external(&redirect["to"], false)?;
    }
    Ok(())
}

pub(super) fn redirects(index: &Index, current: &Value, published: &[Value]) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    let mut positions = BTreeMap::new();
    for row in rows(&current["redirects"])? {
        let from = path(string(&row["from"])?)?;
        // The only change to the resource set is one extra gallery.
        // Its live route on the new draft displaces any previous alias.
        if index.occupied.contains(&from) {
            continue;
        }
        if positions.insert(from.clone(), result.len()).is_some() {
            return Err(Error::Collision);
        }
        let mut redirect = row.clone();
        redirect["from"] = Value::String(from);
        result.push(redirect);
    }
    let now: BTreeMap<_, _> = index
        .resources
        .iter()
        .map(|(key, route)| (key, route))
        .collect();
    let mut seen = BTreeSet::new();
    let mut retain = |from: &str, to: &str| {
        if !seen.insert(from.to_owned())
            || from == "/"
            || from == to
            || index.occupied.contains(from)
        {
            return;
        }
        let item = json!({"from":from,"to":to,"status":301});
        if let Some(&i) = positions.get(from) {
            result[i] = item;
        } else {
            positions.insert(from.to_owned(), result.len());
            result.push(item);
        }
    };
    // A path reused by different resources belongs to its latest
    // published owner. Older aliases can outlive their original releases.
    for site in published {
        if site["id"] != current["id"] || site["workspaceId"] != current["workspaceId"] {
            return Err(Error::Scope);
        }
        let past = Index::new(site)?;
        let mut targets = BTreeMap::new();
        for (key, from) in &past.resources {
            if let Some(to) = now.get(key) {
                targets.insert(from, *to);
                retain(from, to);
            }
        }
        for alias in rows(&site["redirects"])? {
            let to = string(&alias["to"])?;
            if to.starts_with('/')
                && let Some(target) = targets.get(&path(to)?)
            {
                retain(&path(string(&alias["from"])?)?, target);
            }
        }
    }
    for row in &result {
        validate(index, row)?;
    }
    Ok(result)
}
