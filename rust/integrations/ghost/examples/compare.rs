//! Compare only local, synthetic editable metadata.
use serde_json::{Value, json};
use std::io::{self, BufWriter};
use ubeeq_ghost_snapshots::EditablePublication;

fn main() -> Result<(), serde_json::Error> {
    let cases: Vec<EditablePublication> = serde_json::from_reader(io::stdin().lock())?;
    let output: Vec<Value> = cases
        .into_iter()
        .map(|publication| {
            json!({
                "snapshot": publication.snapshot(),
                "hash": publication.publication_hash(),
            })
        })
        .collect();
    serde_json::to_writer(BufWriter::new(io::stdout().lock()), &output)
}
