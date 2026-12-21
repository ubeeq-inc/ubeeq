//! Local line-delimited fixtures for the TypeScript comparison script.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_collection_publications::{
    Eligibility, Native, Publication, Release, Utc, is_released,
    volume::{Collection, Index, Membership},
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Case {
    Work {
        rows: Vec<Value>,
        aliases: Vec<String>,
        destination: String,
        status: String,
        policy: bool,
    },
    Plan {
        publication: Box<Publication>,
        members: Vec<String>,
        eligibility: Vec<Eligibility>,
        now: String,
        read: bool,
    },
    Released {
        release: Release,
        scheduled_at: Option<String>,
        now: String,
    },
    Resolve {
        root: String,
        collections: Vec<Collection>,
        members: Vec<Membership>,
        order: Vec<String>,
    },
}

fn compare(input: Case) -> Value {
    match input {
        Case::Work {
            rows,
            aliases,
            destination,
            status,
            policy,
        } => {
            let native = Native { aliases: &aliases };
            json!({
                "recognized":native.recognizes(&destination),
                "live":native.live(&rows).collect::<Vec<_>>(),
                "resolved":native.resolve(&rows),
                "eligibility":native.eligibility("w","a",&status,&destination,&rows,policy),
            })
        }
        Case::Released {
            release,
            scheduled_at,
            now,
        } => json!(is_released(release, scheduled_at.as_deref(), &now, &Utc)),
        Case::Plan {
            publication,
            members,
            eligibility,
            now,
            read,
        } => {
            let outcome = if read {
                publication.evaluate(&members, &eligibility, &now, &Utc)
            } else {
                publication.plan(&members, &eligibility, &now, &Utc)
            };
            match outcome {
                Ok(record) => json!(record),
                Err(_) => json!({"error":"invalid_collection_publication"}),
            }
        }
        Case::Resolve {
            root,
            collections,
            members,
            order,
        } => {
            let rank = |id: &str| {
                order
                    .iter()
                    .position(|row| row == id)
                    .expect("known collection")
            };
            let result = Index::new("t", "a", &collections, &members, |a, b| {
                rank(a).cmp(&rank(b))
            })
            .and_then(|index| index.resolve(&root));
            match result {
                Ok(record) => json!(record),
                Err(err) => json!({"error":err.to_string()}),
            }
        }
    }
}

fn main() -> io::Result<()> {
    for line in io::stdin().lock().lines() {
        let line = line?;
        let result = serde_json::from_str(&line)
            .map(compare)
            .unwrap_or_else(|_| json!({"error":"invalid_collection_publication"}));
        println!("{result}");
    }
    Ok(())
}
