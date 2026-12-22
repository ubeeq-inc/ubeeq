//! Drive the shared library with synthetic endpoints and an ephemeral test key.
use serde_json::{Value, json};
use ubeeq_collection_metadata::{service::*, *};
mod support;
use support::Fixture;

fn compare(host: &mut Fixture<'_>, input: &Value) -> Result<Value> {
    let body = &input["body"];
    let actor = input["actor"].as_str().unwrap();
    let secret = b"example-only-for-local-tests";
    let header = input["header"].as_str();
    let c = &input["collection"];
    let s = &input["state"];
    let g = &input["graph"];
    let decision = match input["mode"].as_str().unwrap() {
        "view" => return view::render(host, c, s, actor, input["resultId"].as_str()),
        "preview" => return import::preview(host, actor, body, secret),
        "import" => import::Request::parse(header, body)?.decide(
            host,
            actor,
            input.get("collection"),
            s,
            g,
            secret,
        )?,
        "command" => requests::Request::parse(input["operation"].as_str().unwrap(), header, body)?
            .decide(host, c, s, g, actor)?,
        _ => panic!("unexpected fixture mode"),
    };
    Ok(match decision {
        requests::Decision::Replay { result_id } => {
            json!({"replay":true,"resultId":result_id,"reads":host.reads})
        }
        requests::Decision::Commit(plan) => {
            json!({"state":plan.state,"collection":plan.collection,"graph":plan.graph,
            "expectedGraphRevision":plan.expected_graph_revision,"resultId":plan.result_id,
            "actors":plan.authorization_actors,"reads":host.reads})
        }
    })
}
fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let mut data = vec![];
    for input in cases {
        let mut h = Fixture {
            config: &input["host"],
            sequence: 0,
            reads: 0,
        };
        let response = compare(&mut h, &input)
            .unwrap_or_else(|e| json!({"failure":e.to_json(),"reads":h.reads}));
        data.push(response)
    }
    serde_json::to_writer(std::io::stdout().lock(), &data).unwrap();
}
