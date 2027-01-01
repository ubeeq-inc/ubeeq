//! Offline adapter contract oracle. Input and output are JSON fixture arrays.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufWriter};
use ubeeq_publication_reconciliation::{
    Resolution, Snapshot, compare, ghost::EditablePublication, observe, resolve, stable_json,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Case {
    Compare(Option<Snapshot>, Snapshot, Snapshot),
    Resolve(Snapshot, Snapshot, Resolution, Vec<String>),
    Ghost(EditablePublication),
}

fn run(case: Case) -> Value {
    match case {
        Case::Compare(baseline, local, remote) => json!({
            "stable": stable_json(&local),
            "report": compare(baseline.as_ref().unwrap_or(&remote), &local, &remote),
            "observation": observe(baseline.as_ref(), &local, &remote, "2026-11-10T12:00:00Z"),
        }),
        Case::Resolve(local, remote, resolution, excluded) => {
            let keys = excluded.iter().map(String::as_str).collect::<Vec<_>>();
            match resolve(&local, &remote, resolution, &keys) {
                Ok(resolved) => json!(resolved),
                Err(_) => json!({ "confirmationRequired": true }),
            }
        }
        Case::Ghost(publication) => json!({
            "snapshot": publication.snapshot(),
            "hash": publication.publication_hash(),
        }),
    }
}

fn main() -> Result<(), serde_json::Error> {
    let cases: Vec<Case> = serde_json::from_reader(io::stdin().lock())?;
    let output: Vec<_> = cases.into_iter().map(run).collect();
    serde_json::to_writer(BufWriter::new(io::stdout().lock()), &output)
}
