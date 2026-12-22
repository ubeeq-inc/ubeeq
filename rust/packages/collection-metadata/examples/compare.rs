//! Local contract fixture adapter. No network, accounts or persistence.
use serde_json::{Value, json};
use ubeeq_collection_metadata::*;
struct Fixed(u64);
impl Context for Fixed {
    fn create_id(&mut self) -> String {
        self.0 += 1;
        format!("fixed-{}", self.0)
    }
    fn now(&self) -> String {
        "2026-05-01T13:30:00.000Z".to_owned()
    }
}
fn compare(input: &Value) -> Result<Value> {
    let mut ctx = Fixed(0);
    let c = &input["c"];
    let conn = &input["connection"];
    let f = || Field::parse(input["field"].as_str().unwrap()).unwrap();
    let v = &input["value"];
    Ok(match input["op"].as_str().unwrap() {
        "empty" => json!([empty_state(), empty_graph()]),
        "values" => json!([native_metadata(c), cells_from_values(&native_metadata(c))]),
        "project" => project_value(f(), v, &input["endpoint"]),
        "normalized" => json!([normalized_metadata(f(), v), field_hash(f(), v)]),
        "text" => json!([
            description_to_plain_text(v.as_str().unwrap()),
            plain_description_to_rich_text(v.as_str().unwrap())
        ]),
        "hash" => json!(metadata_hash(v)),
        "select" => json!(
            selected_fields(v)?
                .into_iter()
                .map(Field::name)
                .collect::<Vec<_>>()
        ),
        "patch" => {
            assert_metadata_patch(v)?;
            Value::Null
        }
        "apply" => apply_native_metadata(c, v, &ctx.now())?,
        "editable" => {
            assert_editable_metadata(&input["state"], &selected_fields(v)?)?;
            Value::Null
        }
        "reserve" => reserve_metadata_route(&input["graph"], "book", conn, "space")?,
        "commit" => {
            validate_metadata_commit(v)?;
            Value::Null
        }
        "snapshot" | "plan" => {
            let snapshot = metadata_snapshot(
                &mut ctx,
                conn["endpoint"]["identity"].as_str().unwrap(),
                v,
                input["version"].as_str(),
            )?;
            if input["op"] == "snapshot" {
                snapshot
            } else {
                let direction = match input["direction"].as_str() {
                    Some("COPY") => Direction::Copy,
                    Some("INCOMING") => Direction::Incoming,
                    Some("OUTGOING") => Direction::Outgoing,
                    _ => Direction::for_connection(conn),
                };
                plan_metadata(
                    &mut ctx,
                    c,
                    conn,
                    &snapshot,
                    &input["caps"],
                    "actor",
                    direction,
                )?
            }
        }
        _ => panic!("unknown test operation"),
    })
}
fn main() {
    let cases: Vec<Value> =
        serde_json::from_reader(std::io::stdin().lock()).expect("fixture array");
    let output: Vec<_> = cases
        .iter()
        .map(|input| match compare(input) {
            Ok(value) => json!({"value":value}),
            Err(e) => json!({"failure":e.to_json()}),
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &output).unwrap();
}
