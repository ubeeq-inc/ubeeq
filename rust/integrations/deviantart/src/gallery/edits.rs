//! Compute proposed intent rows only. The host owns removal policy,
//! user approval and the transaction that writes these rows.
use super::*;

pub struct Edit<'a> {
    pub add: &'a [String],
    pub remove: &'a [String],
    /// Additional placements are prepared first as separate copies.
    pub additional: bool,
    pub desired: Desired,
}

struct Row<'a> {
    publication: Option<&'a Value>,
    intent: Option<&'a Value>,
    current: Vec<String>,
}

struct Selection<'a> {
    galleries: &'a [String],
    desired: Desired,
    enabled: bool,
    featured: bool,
    edited: bool,
    direct: bool,
    now: &'a str,
}

impl<'a> Inventory<'a> {
    fn rows(&self) -> Result<Vec<Row<'a>>> {
        let active: Vec<_> = self.active().collect();
        let unscoped = self.intent(None);
        if active.is_empty() {
            return Ok(vec![Row {
                publication: None,
                intent: unscoped,
                current: unscoped
                    .map(|i| ids(&i["galleryExternalCollectionIds"]))
                    .transpose()?
                    .unwrap_or_default(),
            }]);
        }
        let single = active.len() == 1;
        active
            .into_iter()
            .map(|p| {
                let id = key(p, "publicationId")?;
                let intent = self
                    .intent(Some(id))
                    .or(if single { unscoped } else { None });
                let mut current = Vec::new();
                if let Some(i) = intent
                    && !i["galleryExternalCollectionIds"].is_null()
                {
                    current = ids(&i["galleryExternalCollectionIds"])?;
                    if !current.is_empty() || !i["gallerySelectionEditedAt"].is_null() {
                        return Ok(Row {
                            publication: Some(p),
                            intent,
                            current,
                        });
                    }
                }
                if let Some(remote) = self.remote.iter().find(|r| r.id == id) {
                    current.clone_from(&remote.membership.ids);
                }
                Ok(Row {
                    publication: Some(p),
                    intent,
                    current,
                })
            })
            .collect()
    }

    fn row_intent(&self, row: &Row<'_>, choice: Selection<'_>) -> Result<Value> {
        if !valid(choice.now) {
            return Err(Error::InvalidRecord);
        }
        let id = row
            .publication
            .map(|p| key(p, "publicationId"))
            .transpose()?;
        let mut next = row.intent.cloned().unwrap_or_else(|| json!({}));
        let scope = self.scope;
        if row.intent.is_none() {
            let code = match id {
                Some(id) => format!("intent:{id}"),
                None => format!("intent:gallery:{}:{}", scope.work, scope.account),
            };
            if self
                .records
                .intents
                .iter()
                .any(|i| i["publicationIntentId"] == code)
            {
                return Err(Error::AmbiguousIntent);
            }
            next["publicationIntentId"] = json!(code);
        }
        if let Some(id) = id {
            next["publicationId"] = json!(id);
        }
        next["tenantId"] = json!(scope.tenant);
        next["creatorId"] = json!(scope.creator);
        next["workId"] = json!(scope.work);
        next["destination"] = json!("deviantart");
        next["integrationAccountId"] = json!(scope.account);
        next["enabled"] = json!(choice.enabled);
        next["desiredStatus"] = json!(choice.desired.as_str());
        next["galleryExternalCollectionIds"] = json!(choice.galleries);
        next["galleryFeature"] = json!(choice.featured);
        if choice.edited {
            next["gallerySelectionEditedAt"] = json!(choice.now);
        }
        let custom = row
            .publication
            .is_some_and(|p| p["providerData"]["metadataPolicy"] == "custom");
        if next["metadataPolicy"].is_null() {
            next["metadataPolicy"] = json!(if custom { "custom" } else { "follow_standard" });
        }
        if next["metadataOverrides"].is_null()
            && (if choice.direct {
                custom
            } else {
                next["metadataPolicy"] == "custom"
            })
        {
            let mut fields = json!({});
            if let Some(p) = row.publication {
                for k in ["title", "description"] {
                    if let Some(v) = p["metadataOverrides"].get(k) {
                        fields[k] = v.clone();
                    }
                }
            }
            next["metadataOverrides"] = fields;
        }
        if next["createdAt"].is_null() {
            next["createdAt"] = json!(choice.now);
        }
        next["updatedAt"] = json!(choice.now);
        Ok(next)
    }

    /// Apply a reviewed placement to a local publication. An old account-
    /// wide choice may follow its sole copy, never an unrelated sibling.
    pub fn placement_intent(
        &self,
        id: &str,
        group: &[String],
        desired: Desired,
        now: &str,
    ) -> Result<Value> {
        let p = self.canonical(id).ok_or(Error::WrongScope)?;
        if p["status"] == "removed" || !p["copy"].is_null() {
            return Err(Error::ManagedOrRemoved);
        }
        if self.busy(p) {
            return Err(Error::InProgress {
                galleries: group.to_owned(),
            });
        }
        if self.groups(group)?.len() != 1 {
            return Err(Error::SeparateCopiesRequired);
        }
        let intent = self.intent(Some(id)).or_else(|| {
            if self.active().count() == 1 {
                self.intent(None)
            } else {
                None
            }
        });
        self.row_intent(
            &Row {
                publication: Some(p),
                intent,
                current: vec![],
            },
            Selection {
                galleries: group,
                desired,
                enabled: true,
                featured: self.regular(&group[0]),
                edited: true,
                direct: false,
                now,
            },
        )
    }

    /// Validate edits before allocating any new copy or touching a record.
    pub fn check_edit(&self, edit: &Edit<'_>) -> Result<()> {
        if edit
            .add
            .iter()
            .any(|id| self.access(id) == Access::Unverified)
        {
            return Err(Error::InvalidAddition);
        }
        let rows = self.rows()?;
        if edit.remove.iter().any(|id| {
            !rows.iter().any(|row| row.current.contains(id))
                && !self.galleries.contains_key(id.as_str())
        }) {
            return Err(Error::InvalidRemoval);
        }
        if rows.iter().any(|r| {
            r.publication.is_some_and(|p| self.busy(p))
                && r.current
                    .iter()
                    .any(|id| edit.add.contains(id) || edit.remove.contains(id))
        }) {
            return Err(Error::EditConflict);
        }
        Ok(())
    }

    /// After checking removal constraints and any authorized additional
    /// placements, reload the staged snapshot and propose each local edit.
    pub fn edit_intents(&self, edit: &Edit<'_>, now: &str) -> Result<Vec<Value>> {
        self.check_edit(edit)?;
        let rows = self.rows()?;
        let current = |id: &String| rows.iter().any(|row| row.current.contains(id));
        if edit.additional && edit.add.iter().any(|id| !current(id)) {
            return Err(Error::SeparateCopiesRequired);
        }
        let add: Vec<_> = edit.add.iter().filter(|id| !current(id)).cloned().collect();
        let target = rows
            .iter()
            .position(|r| r.current.iter().all(|id| self.regular(id)))
            .unwrap_or_default();
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let extending = i == target && !add.is_empty();
            let next = unique(
                row.current
                    .iter()
                    .filter(|id| !edit.remove.contains(id))
                    .cloned()
                    .chain(add.iter().filter(|_| extending).cloned()),
            );
            if !add.is_empty()
                && (next.iter().any(|id| self.access(id) == Access::Unverified)
                    || next.len() > 1 && !next.iter().all(|id| self.regular(id)))
            {
                return Err(Error::SeparateCopiesRequired);
            }
            let exclusive = row.current.iter().any(|id| !self.regular(id));
            let disabled = row.intent.is_some_and(|intent| intent["enabled"] == false)
                && !row.current.iter().any(|id| edit.add.contains(id))
                && !extending;
            let enabled = !(disabled || next.is_empty() && exclusive);
            if let Some(p) = row.publication
                && self.busy(p)
                && !placement::same(&next, &row.current)
            {
                return Err(Error::BusyEdit);
            }
            let featured = if next.is_empty() {
                !exclusive
            } else {
                next.iter().all(|id| self.regular(id))
            };
            let updated = self.row_intent(
                row,
                Selection {
                    galleries: &next,
                    desired: edit.desired,
                    enabled,
                    featured,
                    edited: !edit.add.is_empty() || !edit.remove.is_empty(),
                    direct: true,
                    now,
                },
            )?;
            out.push(updated);
        }
        Ok(out)
    }
}
