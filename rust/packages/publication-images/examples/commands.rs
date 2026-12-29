//! Synchronous fixture adapter for the publication command contract.
//! Reads only caller-provided test records and never opens a store.
use serde_json::{Value, json};
use std::io::{self, Read};
use std::task::{Context, Poll, Waker};
use ubeeq_publication_images::{Error, commands::*};

struct Fixture<'a>(&'a Value);

impl Transaction for Fixture<'_> {
    fn authorize(&self, _: &Subject<'_>, _: Action) -> Result<(), Failure> {
        if self.0["denied"] == true {
            return Err(Failure::new(
                "publication_not_found",
                "Publication not found.",
            ));
        }
        Ok(())
    }
    fn watermark(&self, value: &Value) -> Result<Value, Error> {
        let text = value["text"]
            .as_str()
            .ok_or(Error::InvalidSelection)?
            .trim();
        if text.is_empty() {
            return Err(Error::InvalidSelection);
        }
        Ok(json!({"text":text}))
    }
    fn validate_selection(&self, _: &Subject<'_>, _: &Value, _: &Value) -> Result<(), Failure> {
        if self.0["missingSource"] == true {
            return Err(Failure::new(
                "publication_image_unavailable",
                "Image unavailable.",
            ));
        }
        Ok(())
    }
    async fn validate_legacy(&self, _: &Subject<'_>) -> Result<(), Failure> {
        if self.0["hold"] == true {
            return Err(Failure::new(
                "publication_reconciliation_required",
                "Reconcile first.",
            ));
        }
        Ok(())
    }
    async fn claim(&self, id: &str) -> Result<Option<Value>, Failure> {
        Ok(self.0["claims"].get(id).cloned())
    }
    async fn operation(&self, id: &str) -> Result<Option<Value>, Failure> {
        Ok(self.0["operations"].get(id).cloned())
    }
}

impl DeliveryTransaction for Fixture<'_> {
    fn authorize_delivery(&self, _: &Subject<'_>, _: DeliveryAction) -> Result<(), Failure> {
        if self.0["denied"] == true {
            return Err(Failure::new(
                "publication_not_found",
                "Publication not found.",
            ));
        }
        Ok(())
    }
    async fn review_snapshot(&self, _: &Subject<'_>) -> Result<Value, Failure> {
        if self.0["noReview"] == true {
            panic!("a replay must not request a new image");
        }
        Ok(self.0["snapshot"].clone())
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

async fn execute(f: &Value) -> Result<Value, Failure> {
    let tx = Fixture(f);
    let cmd = &f["input"];
    let subject = Subject::new(
        Scope {
            instance: text(&cmd["instanceId"]),
            creator: text(&cmd["creatorId"]),
            work: text(&cmd["workId"]),
            publication: text(&cmd["publicationId"]),
            home_cell: text(&f["cell"]),
        },
        &f["work"],
        &f["publication"],
    )?;
    let request = text(&cmd["requestId"]);
    let mut extras = Value::Null;
    let plan = match text(&f["action"]) {
        "reviewImage" => {
            let review = subject.review_image(&tx).await?;
            return Ok(json!({"snapshot":review.snapshot,"fingerprint":review.fingerprint}));
        }
        "approve" => {
            let result = subject
                .approve_image(
                    &tx,
                    request,
                    text(&cmd["kind"]),
                    text(&cmd["expectedReviewFingerprint"]),
                )
                .await?;
            extras = json!({"operation":result.operation,"outbox":result.outbox});
            result.change
        }
        "saveImageSelection" => {
            subject
                .configure(
                    &tx,
                    request,
                    cmd.get("expectedConfigurationRevision"),
                    &cmd["selection"],
                )
                .await?
        }
        action => {
            let target = Target {
                connection: text(&cmd["connectionId"]),
                account: &cmd["account"],
                expected_work_revision: cmd["expectedWorkRevision"].as_u64().unwrap_or(0),
                remote: cmd.get("remoteBinding"),
            };
            let kind = match action {
                "adoptOperationalPublication" => Preparation::Adopt(target),
                "adaptLegacyDraft" => Preparation::Adapt(target),
                "retargetOperationalPublication" => Preparation::Move,
                _ => panic!("unknown test action"),
            };
            subject
                .prepare(
                    &tx,
                    kind,
                    request,
                    cmd["expectedPublicationRevision"].as_u64().unwrap(),
                    text(&cmd["targetKey"]),
                    &cmd["intent"],
                )
                .await?
        }
    };
    let mut claims = plan.claims;
    claims.sort_by(|a, b| text(&a["id"]).cmp(text(&b["id"])));
    let mut result = json!({"workRevision":plan.work_revision,"publicationRevision":plan.publication_revision,
        "update":plan.update,"claims":claims,"audit":plan.audit,"replayed":plan.replayed,"appliedRevision":plan.applied_revision,
        "copyKeys":if subject.publication().get("copy").is_some(){Some(copy_claim_keys(&subject)?)}else{None}});
    if let Value::Object(fields) = extras {
        result.as_object_mut().unwrap().extend(fields);
    }
    Ok(result)
}

fn main() {
    let mut buffer = String::new();
    io::stdin().read_to_string(&mut buffer).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&buffer).unwrap();
    for case in &cases {
        let Poll::Ready(result) =
            std::pin::pin!(execute(case)).poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("fixture lookups must be immediate")
        };
        println!(
            "{}",
            result.unwrap_or_else(|e| json!({"code":e.code,"message":e.message}))
        );
    }
}
