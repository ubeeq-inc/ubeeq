//! Offline contract fixture. Accept only a local JSON list on stdin.
use serde::Deserialize;
use serde_json::{Value, to_value};
use ubeeq_publication_preflight::{
    Input, Policy,
    fanvue::{Evidence, evaluate},
    review,
};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Case {
    Review(Box<(Input, Policy)>),
    Fanvue(Evidence),
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cases: Vec<Case> = serde_json::from_reader(std::io::stdin().lock())?;
    let results: Vec<Value> = cases
        .into_iter()
        .map(|case| match case {
            Case::Review(request) => to_value(review(&request.0, &request.1)),
            Case::Fanvue(facts) => to_value(evaluate(facts)),
        })
        .collect::<Result<_, _>>()?;
    serde_json::to_writer(std::io::stdout().lock(), &results)?;
    Ok(())
}
