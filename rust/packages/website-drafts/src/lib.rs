//! Pure website draft transitions. The caller authenticates the editor,
//! reads the scoped drafts, documents and publication history, and commits
//! the proposal under the same authority and revision.
pub mod review;
use serde_json::{Value, json};
use ubeeq_website_routes::{WebsiteError, website_historical_redirects, website_routes};

/// No user data or potentially sensitive URL is included in an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Scope,
    Revision,
    Gallery,
    InvalidWebsite(&'static str),
}
impl From<WebsiteError> for Error {
    fn from(value: WebsiteError) -> Self {
        Self::InvalidWebsite(value.code)
    }
}

const MAX: u64 = (1 << 53) - 1;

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
) -> Result<Value, Error> {
    if current["workspaceId"] != scope.workspace_id
        || current["id"] != scope.website_id
        || current.get("deletedAt").is_some()
    {
        return Err(Error::Scope);
    }
    if scope.expected_revision == 0
        || current["revision"].as_u64() != Some(scope.expected_revision)
        || scope.expected_revision >= MAX
    {
        return Err(Error::Revision);
    }
    if gallery["kind"] != "works"
        || gallery["access"] != "free"
        || !gallery["publicationIds"]
            .as_array()
            .is_some_and(Vec::is_empty)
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
    let mut galleries = match current.get("namedGalleries") {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        _ => return Err(Error::Gallery),
    };
    galleries.push(gallery.clone());
    candidate["namedGalleries"] = Value::Array(galleries);

    if published
        .iter()
        .any(|site| site["workspaceId"] != scope.workspace_id || site["id"] != scope.website_id)
    {
        return Err(Error::Scope);
    }
    // Only the new gallery may displace an existing historical alias.
    // Revalidate the reconciled site against the public renderer's routes.
    candidate["redirects"] = Value::Array(website_historical_redirects(
        &candidate,
        Some(current),
        published,
    )?);
    website_routes(&candidate)?;
    Ok(candidate)
}

#[cfg(test)]
mod tests;
