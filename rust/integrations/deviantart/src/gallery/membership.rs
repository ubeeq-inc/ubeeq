//! A missing membership projection differs from an observed empty gallery list.
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Membership {
    pub ids: Vec<String>,
    pub known: bool,
    pub featured: Option<bool>,
}

impl Membership {
    /// Decode both legacy folder IDs and expanded gallery objects. Featured
    /// is represented separately from the ordinary folder IDs.
    pub fn observed(metadata: &Value) -> Self {
        let mut result = Self::default();
        for name in ["gallery_folder_id", "folderid"] {
            if let Some(v) = metadata.get(name) {
                result.known |= v.is_string();
                result.add(v);
            }
        }
        for name in ["gallery_folders", "galleries"] {
            if let Some(values) = metadata[name].as_array() {
                result.known = true;
                for v in values {
                    result.add(v);
                }
            }
        }
        result.featured = result.known.then_some(result.featured.unwrap_or(false));
        result
    }

    fn add(&mut self, value: &Value) {
        if value["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case("featured"))
        {
            self.featured = Some(true);
            return;
        }
        let raw = if value.is_object() {
            ["folderid", "uuid", "id"]
                .iter()
                .map(|k| &value[*k])
                .find(|v| !v.is_null())
        } else {
            Some(value)
        };
        if let Some(id) = raw.and_then(Value::as_str).map(str::trim)
            && !id.is_empty()
            && !self.ids.iter().any(|existing| existing == id)
        {
            self.ids.push(id.to_owned());
        }
    }

    /// A recorded decision, even a negative one, takes precedence over
    /// historical metadata. Only an active copy may use the old projection.
    pub fn stored(publication: &Value) -> super::Result<Self> {
        let raw = &publication["rawMetadataJson"];
        let ids = super::ids(&publication["externalCollectionIds"])?;
        if publication["syncStatus"] == "active"
            && raw.get("galleryMembershipKnown").is_none()
            && ids.is_empty()
        {
            let observed = Self::observed(raw);
            if observed.known {
                return Ok(observed);
            }
        }
        Ok(Self {
            ids,
            known: raw["galleryMembershipKnown"] == true,
            featured: raw["feature"].as_bool(),
        })
    }
}
