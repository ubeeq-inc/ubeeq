//! Resolve additional local copies before any publication record is changed.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Add { preserve_in_progress: bool },
    Replace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Resolve the stable copy identity and recheck any existing rows.
    Prepare,
    Reuse(String),
    /// No changes to this intent, its schedule or the publication.
    KeepInProgress(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub galleries: Vec<String>,
    pub target: Target,
}

pub(super) fn same(a: &[String], b: &[String]) -> bool {
    let mut a = a.iter().collect::<Vec<_>>();
    let mut b = b.iter().collect::<Vec<_>>();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

impl<'a> Inventory<'a> {
    pub(super) fn groups(&self, selected: &[String]) -> Result<Vec<Vec<String>>> {
        let mut regular = Vec::new();
        let mut exclusive = Vec::new();
        for id in selected {
            match self.access(id) {
                Access::Regular => regular.push(id.clone()),
                Access::Premium | Access::WatchersOnly => exclusive.push(vec![id.clone()]),
                Access::Unverified => return Err(Error::UnverifiedGallery),
            }
        }
        if !regular.is_empty() {
            exclusive.insert(0, regular);
        }
        if exclusive.is_empty() {
            return Err(Error::UnverifiedGallery);
        }
        Ok(exclusive)
    }

    fn existing(&self, group: &[String]) -> Option<&Remote<'a>> {
        self.remote.iter().find(|r| same(&r.membership.ids, group))
    }

    // Moving a deviation between exclusive galleries requires a unique
    // match. Adding a second gallery must leave the first copy in place.
    fn replacement(
        &self,
        groups: &[Vec<String>],
        selected: &[String],
    ) -> Result<Option<(&'a str, &Remote<'a>)>> {
        let unmatched: Vec<_> = groups
            .iter()
            .filter(|g| g.len() == 1 && self.exclusive(&g[0]) && self.existing(g).is_none())
            .collect();
        if unmatched.is_empty() {
            return Ok(None);
        }
        let mut candidates = self.remote.iter().filter(|r| {
            let galleries = &r.membership.ids;
            r.row["syncStatus"] == "active"
                && galleries.len() == 1
                && self.exclusive(&galleries[0])
                && !selected.contains(&galleries[0])
                && !self
                    .intent(Some(r.id))
                    .is_some_and(|i| i["enabled"] == false)
                && self
                    .canonical(r.id)
                    .is_some_and(|p| p["copy"].is_null() && p["status"] == "live")
        });
        let Some(candidate) = candidates.next() else {
            return Ok(None);
        };
        if candidates.next().is_some() {
            return Err(Error::AmbiguousMove);
        }
        if unmatched.len() != 1 {
            return Ok(None);
        }
        let (id, _) = self
            .galleries
            .get_key_value(unmatched[0][0].as_str())
            .ok_or(Error::InvalidRecord)?;
        Ok(Some((*id, candidate)))
    }

    fn regular_source(&self) -> Option<&Remote<'a>> {
        self.remote.iter().find(|r| {
            let ids = &r.membership.ids;
            (!ids.is_empty() || r.membership.featured == Some(true))
                && ids.iter().all(|id| self.regular(id))
                && self
                    .canonical(r.id)
                    .is_some_and(|c| c["copy"].is_null() && c["status"] != "removed")
        })
    }

    /// Include all required galleries before evaluating this operation.
    /// The host checks the audience expected by the actor for each target.
    pub fn plan(
        &self,
        selected: &[String],
        desired: Desired,
        mode: Mode,
    ) -> Result<Vec<Placement>> {
        let selected = unique(selected.iter().cloned());
        let groups = self.groups(&selected)?;
        let replacement = if mode == Mode::Replace {
            self.replacement(&groups, &selected)?
        } else {
            None
        };
        let mut result = Vec::new();
        for group in groups {
            let first = group[0].as_str();
            let regular = self.regular(first);
            let found = self
                .existing(&group)
                .or_else(|| replacement.filter(|(id, _)| *id == first).map(|(_, r)| r))
                .or_else(|| {
                    self.remote
                        .iter()
                        .find(|r| r.membership.ids.len() == 1 && r.membership.ids[0] == first)
                })
                .or_else(|| if regular { self.regular_source() } else { None });
            let mut galleries = group;
            let Some(remote) = found else {
                result.push(Placement {
                    galleries,
                    target: Target::Prepare,
                });
                continue;
            };
            let current = self.canonical(remote.id);
            if current.is_some_and(|p| !p["copy"].is_null() || p["status"] == "removed") {
                return Err(Error::ManagedOrRemoved);
            }
            let intent = self.intent(Some(remote.id));
            if regular {
                let saved = intent
                    .map(|i| ids(&i["galleryExternalCollectionIds"]))
                    .transpose()?
                    .unwrap_or_default();
                galleries = unique(
                    remote
                        .membership
                        .ids
                        .iter()
                        .cloned()
                        .chain(saved.into_iter().filter(|id| self.regular(id)))
                        .chain(galleries),
                );
            }
            let target = match current {
                None => Target::Prepare,
                Some(p) if self.busy(p) => {
                    let preserve = matches!(
                        mode,
                        Mode::Add {
                            preserve_in_progress: true
                        }
                    ) && intent.is_some_and(|i| {
                        i["enabled"] == true
                            && i["desiredStatus"] == desired.as_str()
                            && ids(&i["galleryExternalCollectionIds"])
                                .is_ok_and(|old| same(&old, &galleries))
                    });
                    if !preserve {
                        return Err(Error::InProgress {
                            galleries: remote.membership.ids.clone(),
                        });
                    }
                    Target::KeepInProgress(remote.id.to_owned())
                }
                Some(_) => Target::Reuse(remote.id.to_owned()),
            };
            result.push(Placement { galleries, target });
        }
        Ok(result)
    }
}
