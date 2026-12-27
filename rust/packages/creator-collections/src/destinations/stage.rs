//! Add missing collection placements. The host validates every choice and
//! prepares any separate copies before creating the atomic write set.
use super::*;

/// The caller must explicitly choose whether independent settings are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    Add,
    Replace,
}

pub struct Stage<'a> {
    work: &'a Value,
    publications: &'a [Value],
    intents: &'a [Value],
    choices: Vec<Value>,
    gallery: Vec<GalleryChoice>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GalleryChoice {
    pub account: String,
    pub ids: Vec<String>,
    pub draft: bool,
}

/// The complete set of staged intents for one reviewed gallery account,
/// including its unchanged rows. A preserved publication cannot be altered.
pub struct GalleryResult<'a> {
    pub account: &'a str,
    pub intents: &'a [Value],
    pub preserved: &'a [String],
}

impl<'a> Review<'a> {
    /// Resolve current selections before adding required destinations.
    /// Return None if every placement already exists, regardless of whether
    /// it is scheduled, live or still a draft. Never promote a saved draft.
    pub fn stage(&self, required: &[Value]) -> Result<Option<Stage<'a>>> {
        if required.is_empty() {
            return Ok(None);
        }
        let prior = self.capture(&[])?;
        let mut missing = false;
        for r in required {
            let (platform, account) = pair(r)?;
            let needed = galleries(r)?;
            if platform == "deviantart" && (account.is_none() || needed.is_empty()) {
                return Err(Error::InvalidRecord);
            }
            let mut covered = false;
            for old in prior.iter().filter(|old| same(r, old)) {
                let have = galleries(old)?;
                if platform != "deviantart" || needed.iter().all(|g| have.contains(g)) {
                    covered = true;
                    break;
                }
            }
            missing |= !covered;
        }
        if !missing {
            return Ok(None);
        }
        let choices = merge(prior.iter().chain(required))?;
        self.with_choices(choices).map(Some)
    }

    /// Plan explicit, host-reviewed Work settings. Add preserves current
    /// selections and their schedules. Replace starts with the reviewed list,
    /// including an intentionally empty list. Both modes retain required
    /// placements and require the host to authorize every final choice.
    /// Unlike stage(), this returns a plan even when no placement is missing.
    pub fn apply(
        &self,
        mode: ApplyMode,
        requested: &[Value],
        required: &[Value],
    ) -> Result<Stage<'a>> {
        for row in requested.iter().chain(required) {
            if row["desiredStatus"] == "scheduled" && key(row, "scheduledAt")?.trim().is_empty() {
                return Err(Error::InvalidRecord);
            }
            if row.get("galleryFeature").is_some_and(|v| !v.is_boolean()) {
                return Err(Error::InvalidRecord);
            }
            if row["destination"] == "deviantart" {
                galleries(row)?;
            }
        }
        let prior = match mode {
            ApplyMode::Add => self.capture(&[])?,
            ApplyMode::Replace => Vec::new(),
        };
        self.with_choices(merge(prior.iter().chain(requested).chain(required))?)
    }

    fn with_choices(&self, choices: Vec<Value>) -> Result<Stage<'a>> {
        let mut gallery = Vec::new();
        for row in &choices {
            if row["destination"] == "deviantart" && !galleries(row)?.is_empty() {
                gallery.push(GalleryChoice {
                    account: key(row, "integrationAccountId")?.to_owned(),
                    ids: galleries(row)?
                        .iter()
                        .map(|v| v.as_str().map(str::to_owned).ok_or(Error::InvalidRecord))
                        .collect::<Result<_>>()?,
                    draft: row["desiredStatus"] == "draft",
                });
            }
        }
        Ok(Stage {
            work: self.work,
            publications: self.publications,
            intents: self.intents,
            choices,
            gallery,
        })
    }
}

fn select(intent: &mut Value, row: &Value, now: &str) {
    intent["enabled"] = json!(true);
    intent["desiredStatus"] = row["desiredStatus"].clone();
    let target = "scheduledAt";
    if let Some(time) = row.get(target) {
        intent[target] = time.clone();
    } else if let Some(obj) = intent.as_object_mut() {
        obj.remove(target);
    }
    intent["updatedAt"] = json!(now);
}

impl Stage<'_> {
    /// Authorize the full set, including native destinations, websites and
    /// previously saved connections. Do not trust caller-supplied choices.
    pub fn choices(&self) -> &[Value] {
        &self.choices
    }
    pub fn gallery_choices(&self) -> &[GalleryChoice] {
        &self.gallery
    }

    fn new_intent(&self, row: &Value, id: &str, now: &str) -> Result<Value> {
        if id.trim().is_empty() || self.intents.iter().any(|i| i["publicationIntentId"] == id) {
            return Err(Error::InvalidRecord);
        }
        let mut value = projection(self.work, &["tenantId", "creatorId", "workId"]);
        value["destination"] = row["destination"].clone();
        if let Some(account) = row.get("integrationAccountId") {
            value["integrationAccountId"] = account.clone();
        }
        value["publicationIntentId"] = json!(id);
        value["createdAt"] = json!(now);
        value["updatedAt"] = json!(now);
        Ok(value)
    }

    fn apply_gallery(
        &self,
        choice: &Value,
        result: &GalleryResult<'_>,
        now: &str,
        pending: &mut Vec<Value>,
    ) -> Result<()> {
        let owner = |row: &Value| {
            ["tenantId", "creatorId", "workId"]
                .iter()
                .all(|key| row[*key] == self.work[*key])
        };
        let mut keep: BTreeSet<_> = result.preserved.iter().map(String::as_str).collect();
        if keep.len() != result.preserved.len() {
            return Err(Error::InvalidRecord);
        }
        for old in self.intents.iter().filter(|i| same(i, choice)) {
            if !result
                .intents
                .iter()
                .any(|i| i["publicationIntentId"] == old["publicationIntentId"])
            {
                return Err(Error::InvalidRecord);
            }
        }
        let requested = galleries(choice)?;
        let mut selected = HashSet::new();
        for staged in result.intents {
            if !owner(staged) || !same(staged, choice) {
                return Err(Error::Denied);
            }
            let id = key(staged, "publicationIntentId")?;
            let prior = self.intents.iter().find(|i| i["publicationIntentId"] == id);
            if prior.is_some_and(|i| {
                !same(i, staged)
                    || !i["publicationId"].is_null()
                        && i["publicationId"] != staged["publicationId"]
            }) {
                return Err(Error::Denied);
            }
            if let Some(p) = staged["publicationId"].as_str()
                && keep.remove(p)
            {
                if prior != Some(staged) || staged["enabled"] != true {
                    return Err(Error::InvalidRecord);
                }
                selected.extend(galleries(staged)?.iter());
                continue;
            }
            let ids: Vec<_> = galleries(staged)?
                .iter()
                .filter(|id| requested.contains(id))
                .collect();
            let mut next = staged.clone();
            select(&mut next, choice, now);
            next["gallerySelectionEditedAt"] = json!(now);
            next[GALLERIES] = json!(ids);
            if ids.is_empty() {
                next["enabled"] = json!(false);
                next["desiredStatus"] = staged["desiredStatus"].clone();
                next.as_object_mut()
                    .ok_or(Error::InvalidRecord)?
                    .remove("scheduledAt");
            } else {
                selected.extend(ids);
                if let Some(feature) = choice.get("galleryFeature") {
                    next["galleryFeature"] = feature.clone();
                }
            }
            pending.push(next);
        }
        if !keep.is_empty() || requested.iter().any(|id| !selected.contains(id)) {
            return Err(Error::InvalidRecord);
        }
        Ok(())
    }

    /// Return only writes. A host supplies stable unique IDs and commits
    /// these proposals together with new copies, guards, receipt and audit.
    pub fn finish(
        &self,
        prepared: &[GalleryResult<'_>],
        now: &str,
        mut allocate: impl FnMut(&Value) -> String,
    ) -> Result<Vec<Value>> {
        if now.trim().is_empty() || prepared.len() != self.gallery.len() {
            return Err(Error::InvalidRecord);
        }
        let mut pending = Vec::new();
        let mut untouched = Vec::new();
        for prior in self.intents {
            if !self.choices.iter().any(|c| same(prior, c)) {
                let mut next = prior.clone();
                next["enabled"] = json!(false);
                next["updatedAt"] = json!(now);
                pending.push(next);
            }
        }
        for row in &self.choices {
            if row["destination"] == "deviantart" && !galleries(row)?.is_empty() {
                let account = key(row, "integrationAccountId")?;
                let result = prepared
                    .iter()
                    .find(|p| p.account == account)
                    .ok_or(Error::InvalidRecord)?;
                self.apply_gallery(row, result, now, &mut pending)?;
                untouched.extend(
                    result
                        .intents
                        .iter()
                        .filter(|v| result.preserved.iter().any(|p| v["publicationId"] == *p))
                        .cloned(),
                );
            } else {
                let mut found = false;
                for prior in self.intents.iter().filter(|i| same(i, row)) {
                    found = true;
                    let mut next = prior.clone();
                    select(&mut next, row, now);
                    pending.push(next);
                }
                if !found {
                    let mut next = self.new_intent(row, &allocate(row), now)?;
                    select(&mut next, row, now);
                    pending.push(next);
                }
            }
        }
        // Retain negative evidence for existing live copies. A later read
        // must not assume that a deselected publication has disappeared.
        for p in self
            .publications
            .iter()
            .filter(|p| p["status"] != "removed")
        {
            if !covered(&pending, p) && !covered(&untouched, p) {
                let id = key(p, "publicationId")?;
                let mut row = self.new_intent(p, &format!("setup:{id}"), now)?;
                row["publicationId"] = json!(id);
                row["enabled"] = json!(false);
                row["desiredStatus"] = json!("live");
                pending.push(row);
            }
        }
        let mut seen = HashSet::new();
        for item in pending.iter().chain(&untouched) {
            if !seen.insert(key(item, "publicationIntentId")?) {
                return Err(Error::InvalidRecord);
            }
        }
        Ok(pending)
    }
}
