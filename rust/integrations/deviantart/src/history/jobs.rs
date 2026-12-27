//! Match an exact publication first. Account and Work scope are checked
//! independently, including for job IDs stored on the publication itself.
use super::*;
const FIELDS: &[&str] = &[
    "title",
    "description",
    "tags",
    "collectionExternalIds",
    "allowComments",
    "displayResolution",
    "allowFreeDownload",
    "addWatermark",
    "isMature",
    "matureLevel",
    "matureClassification",
    "isAiGenerated",
    "noAi",
];

fn pending(job: &Value) -> bool {
    matches!(
        job["status"].as_str(),
        Some("queued" | "processing" | "retry_scheduled" | "rate_limited")
    )
}
fn tag_failure(p: &Value) -> bool {
    let sync = &p["sync"];
    sync["status"] == "error"
        && sync["errorCode"] == "preflight_blocked"
        && sync["errorMessage"]
            .as_str()
            .is_some_and(|s| s.to_ascii_lowercase().contains("tags"))
}
fn newer(sync: &mut Value) {
    sync["status"] = json!("local_newer");
    remove(sync, "errorCode");
    remove(sync, "errorMessage");
}
fn attached(row: &Value, job: &Value) -> bool {
    job["payload"]["externalPublicationId"] == row["publicationId"]
        && job["externalAccountId"] == row["integrationAccountId"]
        && ["workId", "assetId"].into_iter().all(|field| {
            job["payload"]
                .get(field)
                .is_none_or(|id| id == &row["workId"])
        })
}
fn fallback(value: &Value, otherwise: &str) -> Value {
    json!(
        value
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(otherwise)
    )
}

impl Journal<'_> {
    fn linked(&self, p: &Value, field: &str) -> Option<&Value> {
        let id = p["providerData"][field].as_str()?;
        self.jobs.get(id).copied().filter(|job| attached(p, job))
    }
    fn latest(&self, p: &Value) -> Result<Option<&Value>> {
        let mut latest = None;
        let mut at = "";
        for job in self.sequence {
            if !attached(p, job)
                || !matches!(job["type"].as_str(), Some("publish" | "remote_update"))
            {
                continue;
            }
            let created = text(&job["createdAt"])?;
            if created > at {
                latest = Some(job);
                at = created
            }
        }
        Ok(latest)
    }

    pub(super) fn job_view(&self, record: &Value, now: &str) -> Result<Projection> {
        let mut view = record.clone();
        if matches!(view["status"].as_str(), Some("queued" | "publishing"))
            && let Some(job) = self.latest(&view)?
            && job["type"] == "publish"
            && matches!(job["status"].as_str(), Some("failed" | "cancelled"))
        {
            view["status"] = json!("failed");
            let sync = &mut view["sync"];
            sync["status"] = json!("error");
            sync["errorCode"] = fallback(&job["errorCode"], "PUBLICATION_STOPPED");
            sync["errorMessage"] = fallback(
                &job["errorMessage"],
                "The previous publication request stopped. Check DeviantArt and Sta.sh before retrying.",
            );
        }
        if let Some(job) = self
            .linked(&view, "stashLabelUpdateJobId")
            .filter(|j| has_labels(j))
        {
            view["providerData"]["stashLabelUpdateStatus"] = json!(text(&job["status"])?);
        }
        let stored_id = view["providerData"]["stashTagReplacementJobId"].as_str();
        let job = if stored_id.is_some() {
            self.linked(&view, "stashTagReplacementJobId")
        } else if tag_failure(&view) {
            self.latest(&view)?
        } else {
            None
        };
        let mut repair = None;
        if let Some(job) = job.filter(|j| j["payload"]["tagMode"] == "replace") {
            let current = job["type"] == "remote_update" && pending(job);
            let id = text(&job["externalSyncJobId"])?;
            let label = view["providerData"].get("stashLabelUpdateStatus").cloned();
            if current && (stored_id != Some(id) || tag_failure(&view)) {
                let (proposed, replace) = reconnect(record, job, now)?;
                if replace {
                    view = proposed.clone()
                }
                if proposed != *record {
                    repair = Some(proposed)
                }
            } else if !current {
                view = record.clone();
            }
            if let Some(status) = label {
                view["providerData"]["stashLabelUpdateStatus"] = status
            }
            view["providerData"]["stashTagReplacementStatus"] = json!(text(&job["status"])?);
        }
        if let Some(job) = self
            .linked(&view, "publicationStatusJobId")
            .filter(|j| j["type"] == "publication_status_sync")
        {
            let mut status = json!({"id":job["externalSyncJobId"],"workId":view["workId"],"publicationId":view["publicationId"],"status":text(&job["status"])?});
            put(&mut status, "nextAttemptAt", job.get("nextAttemptAt"));
            put(&mut status, "error", job.get("errorMessage"));
            put(
                &mut status,
                "outcome",
                job["payload"]
                    .get("statusRefreshResult")
                    .filter(|v| v.is_string()),
            );
            view["providerData"]["publicationStatusCheck"] = status;
        }
        if let Some(job) = self
            .linked(&view, "metadataRetryJobId")
            .filter(|j| j["type"] == "remote_update")
        {
            retry(&mut view, job)?;
        }
        Ok(Projection { view, repair })
    }
}

fn has_labels(job: &Value) -> bool {
    let labels = &job["payload"]["defaultLabels"];
    !labels.is_null() && labels != false && labels != ""
}

/// Only invoked when local tag state missed a pending job. Writes use the
/// canonical row, never the transient fields from a previous projection.
fn reconnect(p: &Value, job: &Value, now: &str) -> Result<(Value, bool)> {
    let mut next = p.clone();
    let mut replace = true;
    let id = &job["externalSyncJobId"];
    if p["status"] == "live" {
        next["providerData"]["metadataRetryJobId"] = id.clone();
        next["providerData"]["metadataRetryStartedAt"] = json!(text(&job["createdAt"])?);
        next["providerData"]["metadataReviewRequired"] = json!(false);
        newer(&mut next["sync"]);
        next["updatedAt"] = job["createdAt"].clone();
    } else if p["status"] == "draft" {
        if !gallery::valid(now) {
            return Err(Error::InvalidRecord);
        }
        if has_labels(job) {
            next["providerData"]["stashLabelUpdateJobId"] = id.clone();
            next["providerData"]["stashLabelUpdateStatus"] = job["status"].clone();
            replace = false;
        } else {
            next["providerData"]["stashTagReplacementJobId"] = id.clone();
            next["providerData"]["stashTagReplacementStatus"] = job["status"].clone();
            next["providerData"]["stashTagsAcceptedUnverified"] = json!(false);
            if !matches!(
                p["sync"]["status"].as_str(),
                Some("error" | "conflict" | "remote_newer")
            ) || tag_failure(p)
            {
                newer(&mut next["sync"]);
            }
        }
        next["updatedAt"] = json!(now);
    } else {
        return Ok((p.clone(), false));
    }
    Ok((next, replace))
}

fn select(input: &Value, fields: &[&str]) -> Value {
    let mut out = json!({});
    for field in fields {
        if let Some(value) = input.get(*field) {
            out[*field] = value.clone()
        }
    }
    out
}

fn retry(p: &mut Value, job: &Value) -> Result<()> {
    let data = &job["payload"];
    let fields = data
        .as_object()
        .ok_or(Error::InvalidRecord)?
        .keys()
        .filter(|k| FIELDS.contains(&k.as_str()))
        .collect::<Vec<_>>();
    let mut summary = json!({"id":job["externalSyncJobId"],"status":text(&job["status"])?,"fields":fields,
        "verifying":matches!(job["errorCode"].as_str(),Some("REMOTE_UPDATE_VERIFYING"|"REMOTE_UPDATE_VERIFICATION_UNAVAILABLE")),
        "waitingForPreviousUpdate":job["errorCode"]=="WAITING_FOR_PUBLICATION_UPDATE"||(!data["_previousPublicationWrite"].is_null()&&data["_previousPublicationWrite"]!=false&&job["attemptCount"]==0)
    });
    put(
        &mut summary,
        "startedAt",
        p["providerData"].get("metadataRetryStartedAt"),
    );
    put(&mut summary, "nextAttemptAt", job.get("nextAttemptAt"));
    put(&mut summary, "message", job.get("errorMessage"));
    if let Some(tags) = data.get("tagMismatch") {
        summary["tagMismatch"] = select(
            tags,
            &[
                "missingTags",
                "unexpectedTags",
                "possiblyUnacceptedTags",
                "checks",
                "firstMissingAt",
                "lastCheckedAt",
            ],
        );
    }
    if let Some(backoff) = data.get("verificationBackoff") {
        let mut safe = select(
            backoff,
            &[
                "acceptedAt",
                "checks",
                "writes",
                "nextAction",
                "retryUntil",
                "nextAttemptAt",
                "retryFields",
            ],
        );
        if let Some(issue) = backoff.get("issue") {
            safe["issue"] = select(issue, &["kind", "fields", "message"])
        }
        summary["verificationBackoff"] = safe;
    }
    let accepted = data["_remoteUpdateVerification"]
        .get("writtenAt")
        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        .or_else(|| data["verificationBackoff"].get("acceptedAt"));
    put(&mut summary, "acceptedAt", accepted);
    p["providerData"]["metadataRetry"] = summary;
    if pending(job) {
        newer(&mut p["sync"])
    }
    Ok(())
}
