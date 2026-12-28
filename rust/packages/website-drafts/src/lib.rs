//! Pure website draft transitions. The caller authenticates the editor,
//! reads the scoped drafts, documents and publication history, and commits
//! the proposal under the same authority and revision.
mod design;
mod gallery;
mod history;
mod links;
mod routes;

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// No user data or potentially sensitive URL is included in an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Scope,
    Revision,
    Gallery,
    InvalidWebsite,
    InvalidPath,
    Collision,
    Redirect,
    InvalidUrl,
}
type Result<T> = std::result::Result<T, Error>;
use Error::InvalidWebsite as Invalid;
const MAX: u64 = (1 << 53) - 1;

fn string(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Invalid)
}

fn text(v: &Value) -> Result<&str> {
    string(v).and_then(|s| {
        if s.trim().is_empty() {
            Err(Invalid)
        } else {
            Ok(s)
        }
    })
}

fn id(v: &Value) -> Result<&str> {
    text(v).and_then(|s| {
        if s.len() <= 160
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:-".contains(&b))
        {
            Ok(s)
        } else {
            Err(Invalid)
        }
    })
}

fn number(v: &Value) -> Result<u64> {
    v.as_u64().filter(|n| *n <= MAX).ok_or(Invalid)
}

fn revision(v: &Value) -> Result<u64> {
    number(&v["revision"]).and_then(|n| if n > 0 { Ok(n) } else { Err(Error::Revision) })
}

fn rows(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(Invalid)
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a [Value]> {
    v.get(key).map_or(Ok(&[]), rows)
}

fn optional_str<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>> {
    v.get(key).map(string).transpose()
}

fn one_of(v: &Value, choices: &[&str]) -> Result<()> {
    if choices.contains(&string(v)?) {
        Ok(())
    } else {
        Err(Invalid)
    }
}

fn check(condition: bool) -> Result<()> {
    if condition { Ok(()) } else { Err(Invalid) }
}

/// Bind the operation to the storage key and optimistic revision from
/// the host. The identity on whose behalf the site is edited may differ
/// from the workspace. The host must authorize both.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub workspace_id: &'a str,
    pub website_id: &'a str,
    pub expected_revision: u64,
}

/// Propose one empty Works gallery. The host must verify editing rights
/// on the site and all referenced documents before committing the result.
/// Supply only verified published snapshots in newest-first order.
/// No other part of the site can be supplied by the requesting editor.
pub fn append_empty_gallery(
    scope: Scope<'_>,
    current: &Value,
    gallery: &Value,
    published: &[Value],
) -> Result<Value> {
    if current["workspaceId"] != scope.workspace_id
        || current["id"] != scope.website_id
        || current.get("deletedAt").is_some()
    {
        return Err(Error::Scope);
    }
    if revision(current)? != scope.expected_revision || scope.expected_revision >= MAX {
        return Err(Error::Revision);
    }
    if gallery["kind"] != "works"
        || gallery["access"] != "free"
        || !rows(&gallery["publicationIds"])?.is_empty()
        || gallery.as_object().ok_or(Error::Gallery)?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "id" | "title" | "slug" | "parentId" | "kind" | "access" | "publicationIds"
            )
        })
    {
        return Err(Error::Gallery);
    }
    let mut candidate = current.clone();
    candidate["revision"] = json!(scope.expected_revision + 1);
    let mut galleries = list(current, "namedGalleries")?.to_vec();
    galleries.push(gallery.clone());
    candidate["namedGalleries"] = Value::Array(galleries);

    let index = routes::Index::new(&candidate)?;
    // All existing resources keep their paths. A new gallery can reclaim
    // a historical alias, but never a current page or gallery route.
    let redirects = history::redirects(&index, current, published)?;
    candidate["redirects"] = Value::Array(redirects);
    Ok(candidate)
}

#[cfg(test)]
mod tests;
