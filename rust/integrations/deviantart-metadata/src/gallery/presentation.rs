//! Fixed requests for changing a folder's cover or position. The caller
//! must authorize the target, reserve each effect before transmission,
//! and retain that reservation until the corresponding reply is verified.
use super::{GalleryError, folder_id, identifier, invalid, valid_reply};
use serde_json::Value;
use url::form_urlencoded::Serializer;

const UNKNOWN: GalleryError = GalleryError {
    code: "reconciliation_required",
    message: "Verify the gallery and Sta.sh before considering another write.",
};

/// A folder position is independent of the order of the Works in it.
pub struct Request {
    url: &'static str,
    form: String,
}

impl Request {
    pub fn cover(folder: &str, deviation: &str) -> Result<Self, GalleryError> {
        if !folder_id(deviation) {
            return Err(invalid("Choose a confirmed cover deviation UUID."));
        }
        Self::new(
            folder,
            "cover_deviationid",
            deviation,
            "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update",
        )
    }

    pub fn position(folder: &str, index: u64) -> Result<Self, GalleryError> {
        if index > 9_007_199_254_740_991 {
            return Err(invalid("Choose a valid gallery position."));
        }
        Self::new(
            folder,
            "position",
            &index.to_string(),
            "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update_order",
        )
    }

    fn new(
        folder: &str,
        field: &str,
        value: &str,
        url: &'static str,
    ) -> Result<Self, GalleryError> {
        if !identifier(folder) {
            return Err(invalid("Choose a valid gallery identifier."));
        }
        let form = Serializer::new(String::new())
            .append_pair("folderid", folder)
            .append_pair(field, value)
            .finish();
        Ok(Self { url, form })
    }

    pub fn url(&self) -> &'static str {
        self.url
    }
    pub fn form(&self) -> &str {
        &self.form
    }

    /// HTTP success alone cannot resolve an attempt. Some responses omit
    /// the affected resource. If supplied, its identity must agree.
    pub fn confirm(self, status: u16, body: &Value) -> Result<(), GalleryError> {
        if !valid_reply(status, body) || body["success"] != true {
            return Err(UNKNOWN);
        }
        for (name, expected) in url::form_urlencoded::parse(self.form.as_bytes()) {
            if let Some(value) = body.get(name.as_ref()) {
                let matches = value.as_str() == Some(expected.as_ref())
                    || name == "position"
                        && value.as_u64().is_some_and(|n| n.to_string() == expected);
                if !matches {
                    return Err(UNKNOWN);
                }
            }
        }
        Ok(())
    }
}

/// A Sta.sh item receipt is independent of the gallery mutation. Save the
/// item even if a fresh, owner-checked read is needed for the cover UUID.
#[derive(Debug, PartialEq, Eq)]
pub struct Upload {
    pub item_id: String,
    pub deviation_id: Option<String>,
}

impl Upload {
    pub fn observe(status: u16, body: &Value) -> Result<Self, GalleryError> {
        if !valid_reply(status, body) {
            return Err(UNKNOWN);
        }
        let id = body
            .get("itemid")
            .filter(|id| !id.is_null())
            .unwrap_or(&body["id"]);
        let number = id
            .as_u64()
            .map(u128::from)
            .or_else(|| {
                let s = id.as_str()?;
                let n = s.parse::<u128>().ok()?;
                (s == n.to_string()).then_some(n)
            })
            .filter(|n| *n != 0)
            .ok_or(UNKNOWN)?;
        Ok(Self {
            item_id: number.to_string(),
            deviation_id: body["deviationid"]
                .as_str()
                .filter(|v| folder_id(v))
                .map(str::to_owned),
        })
    }
}
