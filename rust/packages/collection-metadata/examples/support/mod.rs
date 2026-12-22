//! One deterministic, read-only adapter for the JavaScript contract suite.
use serde_json::Value;
use ubeeq_collection_metadata::{service::*, *};

pub struct Fixture<'a> {
    pub config: &'a Value,
    pub sequence: usize,
    pub reads: usize,
}
impl Context for Fixture<'_> {
    fn create_id(&mut self) -> String {
        self.sequence += 1;
        format!("fixed-{}-{}", self.config["case"], self.sequence)
    }
    fn now(&self) -> String {
        self.config["now"]
            .as_str()
            .unwrap_or("2026-05-01T13:30:00.000Z")
            .into()
    }
}
impl Host for Fixture<'_> {
    fn tenant(&self) -> &str {
        self.config["tenant"].as_str().unwrap_or("space")
    }
    fn creator(&self) -> &str {
        self.config["creator"].as_str().unwrap_or("author")
    }
    fn cell(&self) -> &str {
        self.config["cell"].as_str().unwrap_or("home")
    }
    fn enabled(&self) -> bool {
        self.config["enabled"] != false
    }
    fn can_manage(&self, actor: &str) -> bool {
        actor == "editor" || actor == "owner" && self.config["revoked"] != true
    }
    fn legacy(&self, _: &Value) -> Result<Legacy> {
        Ok(Legacy {
            endpoints: self.config["legacy"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            publication_identities: self.config["publications"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|x| format!("native:space:collection:{}", x.as_str().unwrap()))
                .collect(),
        })
    }
    fn endpoints(&self, _: &Value, _: &str) -> Result<Vec<Value>> {
        Ok(self.config["endpoints"].as_array().unwrap().clone())
    }
    fn read(&mut self, _: &Value, _: &Value, _: &str, ep: &Value) -> Result<Observation> {
        self.reads += 1;
        let identity = ep["identity"].as_str().unwrap();
        if self.config["rejectRead"] == self.reads || self.config["rejectEndpoint"] == identity {
            return Err(Error::new("unavailable_value", "Read unavailable."));
        }
        let remote = &self.config["remote"][identity];
        let snapshot = metadata_snapshot(
            self,
            identity,
            &remote["fields"],
            remote["version"].as_str(),
        )?;
        Ok(Observation {
            snapshot,
            capabilities: remote["capabilities"].clone(),
        })
    }
    fn validate_destination(&self, _: &Value, conn: &Value) -> Result<()> {
        if self.config["rejectDestination"] == true
            || conn["endpoint"]["kind"] != "native-publication"
        {
            return Err(Error::new("permission_denied", "Destination unavailable."));
        }
        Ok(())
    }
}

impl view::Presentation for Fixture<'_> {
    fn capabilities(&self, _: &Value, _: &Value, _: &str, endpoint: &Value) -> Result<Value> {
        let identity = endpoint["identity"].as_str().unwrap();
        if self.config["rejectEndpoint"] == identity {
            return Err(Error::new("permission_denied", "Reconnect."));
        }
        Ok(self.config["remote"][identity]["capabilities"].clone())
    }
    fn cover_url(&self, _: &str, _: &Value, key: &str) -> Result<Option<String>> {
        Ok((key == "approved").then(|| "https://preview.invalid/approved".into()))
    }
}

impl import::Source for Fixture<'_> {
    fn gallery(&self, _: &str, account: &str, gallery: &str) -> Result<Value> {
        let current = &self.config["gallery"];
        if current["accountId"] != account || self.config["galleryId"] != gallery {
            return Err(Error::new(
                "permission_denied",
                "Choose an authorized platform collection.",
            ));
        }
        Ok(current.clone())
    }
}
