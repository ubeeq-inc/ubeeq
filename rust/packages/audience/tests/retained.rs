//! Only the local parity driver invokes this test. It supplies synthetic
//! inputs on stdin and keeps replies in a private child-process pipe.
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ubeeq_audience::{Change, Error, Notice, email, mailing::*, photography::*};

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("invalid fixture")
}
fn notice(value: Option<Notice>) -> Value {
    value
        .map(|n| json!([n.email, n.subject, n.message]))
        .unwrap_or(Value::Null)
}
fn result(r: Result<Value, Error>) -> Value {
    match r {
        Ok(v) => v,
        Err(e) => json!({"error":[e.status,e.message]}),
    }
}
fn changed<R: serde::Serialize>(c: Change<State, R>) -> Value {
    json!({"reply":c.reply,"state":c.record,"notice":notice(c.notice)})
}
fn run(row: &Value) -> Result<Value, Error> {
    let now = row["now"].as_i64().unwrap_or_default();
    let field = |name: &str| row[name].as_str().unwrap_or_default();
    let input = &row["input"];
    let profile = || read::<Profile>(&row["profile"]);
    let state = || read::<State>(&row["state"]);
    let id = field("id");
    let secret = field("secret");
    Ok(match field("op") {
        "defaults" => json!([Profile::default(), State::default()]),
        "email" => json!(email(input)?),
        "csv" => json!(subscribers_csv(&read::<Vec<Subscriber>>(input))),
        "subscribe" => {
            let p = profile();
            let request = Signup::new(&p, input, field("ip"), now)?;
            let rate = request.reserve(read(&row["rate"]))?.record;
            let mut output = result(
                request
                    .subscribe(field("creator"), field("origin"), read(&row["previous"]))
                    .map(|c| json!({"reply":c.reply,"record":c.record,"notice":notice(c.notice)})),
            );
            if row["fail"] == true && output.get("error").is_none() {
                output.as_object_mut().unwrap().remove("reply");
                output["error"] = json!([
                    SIGNUP_DELIVERY_FAILED.status,
                    SIGNUP_DELIVERY_FAILED.message
                ]);
            }
            output["rate"] = json!(rate);
            output
        }
        "confirm" => {
            let change = confirm(
                &profile(),
                field("creator"),
                field("origin"),
                id,
                secret,
                read(&row["previous"]),
                now,
            )?;
            json!({"reply":change.reply(row["fail"]!=true),"record":change.subscriber.record,
                "grant":change.grant,"notice":notice(change.subscriber.notice)})
        }
        "unsubscribe" => {
            let c = unsubscribe(id, secret, read(&row["previous"]))?;
            json!({"reply":c.reply,"record":c.record})
        }
        mode @ ("offer" | "grant") => {
            let grant: Option<Grant> = read(&row["grant"]);
            let p = profile();
            let offer = verify_download(
                if mode == "grant" {
                    Download::Mailing
                } else {
                    Download::FreeOffer
                },
                &p,
                id,
                grant.as_ref(),
                secret,
                now,
            )?;
            json!({"offer":offer,"grant":grant})
        }
        "request" => {
            let c = state().request_code(input, field("scope"), field("ip"), now)?;
            if row["fail"] == true && c.notice.is_some() {
                let id = c.reply["challengeId"].as_str().unwrap();
                let change = c.record.failed_delivery(id, now)?;
                json!({"state":change.record,"error":[CODE_DELIVERY_FAILED.status,CODE_DELIVERY_FAILED.message]})
            } else {
                changed(c)
            }
        }
        "verify" => {
            let c = state().verify_code(id, secret, now)?;
            let mut output = result(c.reply.map(|v| json!({"reply":v})));
            output["state"] = json!(c.record);
            output
        }
        "session" => json!(state().session(secret, field("scope"), now)?),
        "gallery" => json!(state().gallery(id, secret, now)?),
        "book" => changed(state().book(secret, input, now)?),
        "logout" => changed(state().logout(secret, now)?),
        _ => panic!("unknown fixture operation"),
    })
}

#[test]
#[ignore = "scripts/verify-audience-rust-parity.mjs"]
fn compare_synthetic_cases() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let results: Vec<_> = cases.iter().map(|row| result(run(row))).collect();
    println!(
        "AUDIENCE_RESULTS {}",
        serde_json::to_string(&results).unwrap()
    );
}
