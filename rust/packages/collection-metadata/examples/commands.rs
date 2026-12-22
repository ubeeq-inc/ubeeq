//! One deterministic, read-only adapter for the JavaScript contract suite.
use serde_json::{Value, json};
use ubeeq_collection_metadata::{service::*, *};

struct Fixture<'a> {
    config: &'a Value,
    sequence: usize,
    reads: usize,
}
impl Context for Fixture<'_> {
    fn create_id(&mut self) -> String {
        self.sequence += 1;
        format!("fixed-{}-{}", self.config["case"], self.sequence)
    }
    fn now(&self) -> String {
        "2026-05-01T13:30:00.000Z".into()
    }
}
impl Host for Fixture<'_> {
    fn tenant(&self) -> &str {
        "space"
    }
    fn creator(&self) -> &str {
        "author"
    }
    fn cell(&self) -> &str {
        "home"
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

fn compare(input: Value) -> Value {
    let mut host = Fixture {
        config: &input["host"],
        sequence: 0,
        reads: 0,
    };
    let result = execute(
        &mut host,
        &input["collection"],
        &input["state"],
        &input["graph"],
        input["actor"].as_str().unwrap(),
        input["operation"].as_str().unwrap(),
        &input["body"],
    );
    match result {
        Ok(plan) => json!({"state":plan.state,"collection":plan.collection,"graph":plan.graph,
            "expectedGraphRevision":plan.expected_graph_revision,"resultId":plan.result_id,
            "actors":plan.authorization_actors,"reads":host.reads}),
        Err(e) => json!({"failure":e.to_json(),"reads":host.reads}),
    }
}
fn main() {
    let inputs: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let out: Vec<_> = inputs.into_iter().map(compare).collect();
    serde_json::to_writer(std::io::stdout().lock(), &out).unwrap();
}
