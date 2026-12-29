//! Fixed-origin folder requests and strict provider acknowledgements.
//! Hosts must authenticate the account, bound bytes before decoding, recheck
//! access on every request, and journal writes before sending them once.
use crate::{
    inventory::{identifier, verified_count},
    readback::{trimmed, uuid},
};
use serde_json::Value;
use url::{Url, form_urlencoded};

mod links;
pub use links::{gallery_index, public_url};

const ROOT: &str = "https://www.deviantart.com/api/v1/oauth2/gallery/";
const MAX_PAGES: usize = 200;
const MAX_FOLDERS: usize = 10_000;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Identity,
    Unsupported,
    InvalidName,
    Description,
    Parent,
    Catalogue,
    Budget,
    Reserved,
    UnknownSize,
    NotEmpty,
    HasChildren,
    Unverified,
    Unconfirmed,
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(trimmed).filter(|s| !s.is_empty())
}

fn id(v: &Value) -> Result<&str, Error> {
    ["folderid", "uuid", "id"]
        .into_iter()
        .find_map(|key| text(&v[key]))
        .filter(|id| identifier(id))
        .ok_or(Error::Identity)
}

fn successful(payload: &Value) -> bool {
    payload["error"].is_null()
        && payload["status"] != "error"
        && (payload.get("success").is_none() || payload["success"] == true)
}

/// Only an explicitly regular folder can be submitted. The requested
/// parent, if any, must already be authorized by the host.
pub struct Creation<'a> {
    name: &'a str,
    description: Option<&'a str>,
    parent: Option<&'a str>,
}

pub struct Created<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

impl<'a> Creation<'a> {
    pub fn new(
        kind: &str,
        name: &'a str,
        description: Option<&'a str>,
        parent: Option<&'a str>,
    ) -> Result<Self, Error> {
        if kind != "regular" {
            return Err(Error::Unsupported);
        }
        if name.bytes().any(|b| b < 32 || b == 127) {
            return Err(Error::InvalidName);
        }
        let name = trimmed(name);
        if name.is_empty() || name.encode_utf16().count() > 50 {
            return Err(Error::InvalidName);
        }
        if description.is_some_and(|s| s.encode_utf16().count() > 10_000) {
            return Err(Error::Description);
        }
        if parent.is_some_and(|id| !uuid(id)) {
            return Err(Error::Parent);
        }
        Ok(Self {
            name,
            description,
            parent,
        })
    }

    pub fn url(&self) -> Url {
        Url::parse(&format!("{ROOT}folders/create")).expect("fixed gallery URL")
    }

    pub fn form(&self) -> String {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("folder", self.name);
        if let Some(value) = self.description {
            form.append_pair("description", value);
        }
        if let Some(value) = self.parent {
            form.append_pair("parent_folderid", value);
        }
        form.finish()
    }

    /// Decode only an authenticated successful HTTP response. A lost or
    /// invalid receipt must be reconciled before another submission.
    pub fn receipt(self, reply: &'a Value) -> Result<Created<'a>, Error> {
        if !successful(reply) {
            return Err(Error::Unconfirmed);
        }
        let id = id(reply).map_err(|_| Error::Unconfirmed)?;
        let name = text(&reply["name"]).unwrap_or(self.name);
        if name.len() > 16384 || name.chars().any(char::is_control) {
            return Err(Error::Unconfirmed);
        }
        Ok(Created { id, name })
    }
}

/// One fresh catalogue for one authenticated username and folder. Discard
/// the entire scan on a malformed, looping, oversized or ambiguous page.
pub struct Scan<'a> {
    account: &'a str,
    folder: &'a str,
    offset: u64,
    pages: usize,
    folders: usize,
    candidate: Option<Result<(), Error>>,
    children: bool,
}

pub enum Progress<'a> {
    Next(Scan<'a>),
    Missing,
    Present(Present<'a>),
}

pub struct Present<'a> {
    account: &'a str,
    folder: &'a str,
    eligible: Result<(), Error>,
}

pub struct Probe<'a> {
    account: &'a str,
    folder: &'a str,
}

impl<'a> Scan<'a> {
    pub fn new(account: &'a str, folder: &'a str) -> Result<Self, Error> {
        if !identifier(account)
            || !identifier(folder)
            || matches!(
                folder.to_ascii_lowercase().as_str(),
                "all" | "folders" | "featured" | "scraps"
            )
        {
            return Err(Error::Identity);
        }
        Ok(Self {
            account,
            folder,
            offset: 0,
            pages: 0,
            folders: 0,
            candidate: None,
            children: false,
        })
    }

    pub fn url(&self) -> Url {
        let mut url = Url::parse(&format!("{ROOT}folders")).expect("fixed catalogue URL");
        url.query_pairs_mut().extend_pairs([
            ("username", self.account),
            ("calculate_size", "true"),
            ("with_session", "true"),
            ("mature_content", "true"),
            ("filter_empty_folder", "false"),
            ("offset", &self.offset.to_string()),
            ("limit", "50"),
        ]);
        url
    }

    fn record(&mut self, row: &Value, depth: usize) -> Result<(), Error> {
        self.folders += 1;
        if depth > 10 || self.folders > MAX_FOLDERS {
            return Err(Error::Budget);
        }
        let key = id(row)?;
        for field in ["parent", "parent_folderid", "parent_id"] {
            if !row[field].is_null() && row[field] != "" {
                let parent = text(&row[field])
                    .filter(|id| identifier(id))
                    .ok_or(Error::Catalogue)?;
                self.children |= parent.eq_ignore_ascii_case(self.folder);
            }
        }
        let nested = match row.get("subfolders") {
            None | Some(Value::Null) => &[][..],
            Some(v) => v.as_array().ok_or(Error::Catalogue)?.as_slice(),
        };
        if key.eq_ignore_ascii_case(self.folder) {
            if self.candidate.is_some() {
                return Err(Error::Catalogue);
            }
            self.children |= !nested.is_empty();
            self.candidate = Some(
                match text(&row["name"]).map(str::to_ascii_lowercase).as_deref() {
                    None => Err(Error::Unverified),
                    Some("all" | "featured" | "scraps") => Err(Error::Reserved),
                    Some(_) => match verified_count(&row["size"]) {
                        Some(0) => Ok(()),
                        Some(_) => Err(Error::NotEmpty),
                        None => Err(Error::UnknownSize),
                    },
                },
            );
        }
        for child in nested {
            self.record(child, depth + 1)?;
        }
        Ok(())
    }

    pub fn advance(mut self, reply: &Value) -> Result<Progress<'a>, Error> {
        if !successful(reply) {
            return Err(Error::Catalogue);
        }
        let rows = reply["results"].as_array().ok_or(Error::Catalogue)?;
        if rows.len() > 50 {
            return Err(Error::Budget);
        }
        self.pages += 1;
        for row in rows {
            self.record(row, 0)?;
        }
        if reply["has_more"].as_bool().ok_or(Error::Catalogue)? {
            if self.pages >= MAX_PAGES {
                return Err(Error::Budget);
            }
            self.offset = verified_count(&reply["next_offset"])
                .filter(|n| *n > self.offset)
                .ok_or(Error::Catalogue)?;
            return Ok(Progress::Next(self));
        }
        let Some(eligible) = self.candidate else {
            return if self.children {
                Err(Error::Catalogue)
            } else {
                Ok(Progress::Missing)
            };
        };
        Ok(Progress::Present(Present {
            account: self.account,
            folder: self.folder,
            eligible: eligible.and(if self.children {
                Err(Error::HasChildren)
            } else {
                Ok(())
            }),
        }))
    }
}

impl<'a> Present<'a> {
    /// A present folder rules out local reconciliation, even if ineligible.
    pub fn probe(self) -> Result<Probe<'a>, Error> {
        self.eligible?;
        Ok(Probe {
            account: self.account,
            folder: self.folder,
        })
    }
}

impl Probe<'_> {
    pub fn url(&self) -> Url {
        let mut url = Url::parse(&format!("{ROOT}{}", self.folder)).expect("validated folder");
        url.query_pairs_mut().extend_pairs([
            ("username", self.account),
            ("mature_content", "true"),
            ("with_session", "true"),
            ("limit", "1"),
            ("offset", "0"),
        ]);
        url
    }

    /// Check the unfiltered raw reply, including unfamiliar items. Only
    /// the caller's separately authorized, fenced writer may POST an
    /// empty form to this URL. Never replay a lost acknowledgement.
    pub fn removal_url(self, reply: &Value) -> Result<Url, Error> {
        if !successful(reply)
            || !reply["results"].as_array().is_some_and(Vec::is_empty)
            || reply["has_more"] != false
        {
            return Err(Error::Unverified);
        }
        Url::parse(&format!("{ROOT}folders/remove/{}", self.folder)).map_err(|_| Error::Identity)
    }
}

/// Only call on the successful response to the bound removal request.
pub fn removed(reply: &Value) -> Result<(), Error> {
    if !successful(reply) || reply["success"] != true {
        return Err(Error::Unconfirmed);
    }
    Ok(())
}
