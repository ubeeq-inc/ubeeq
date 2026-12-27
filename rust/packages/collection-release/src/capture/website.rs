use super::*;

/// Resolve the selected gallery and hosting target under the requesting
/// actor. Supply deployment records only from that same workspace.
pub struct Website<'a> {
    pub destination: &'a str,
    pub gallery: &'a Value,
    pub records: observations::Website<'a>,
}

impl Scope<'_> {
    pub(super) fn websites(
        &self,
        out: &mut Selected,
        mode: Mode,
        data: &Inventory<'_>,
    ) -> Result<()> {
        for link in items(self.collection, "websiteConnections")? {
            let destination = field(link, "destinationId")?;
            let mut matches = data
                .websites
                .iter()
                .filter(|w| w.destination == destination);
            let Some(site) = matches.next() else { continue };
            let target = site.records.target;
            let gallery = site.gallery;
            let key = field(gallery, "id")?;
            let id = field(target, "id")?;
            if matches.next().is_some()
                || gallery["kind"] != "works"
                || (!gallery["hostingTargetId"].is_null() && gallery["hostingTargetId"] != id)
                || target["serving"] == "suspended"
                || target.get("tenantId").is_some_and(|v| v != self.tenant)
            {
                return Err(InvalidInput);
            }
            let connection = if target["connectionId"].is_null() {
                id
            } else {
                field(target, "connectionId")?
            };
            let binding = json!({"provider":"website","accountId":field(target,"accountId")?,"connectionId":connection,"targetId":id,"postType":format!("gallery:{key}")});
            let mut add = |work: &str,
                           publication: &str,
                           rev: &Value,
                           version: &str,
                           access: &str| {
                out.add(json!({"kind":"website","workId":work,"publicationId":publication,"target":binding,"required":true,
                "placementId":key,"contentRevision":revision(rev)?,"collectionRevision":version,"audience":access,
                "deploymentRevision":fingerprint(&json!([version,publication,rev]))}))
            };
            if mode == Mode::Baseline {
                if target["serving"] != "active" || target["activeAttemptId"].is_null() {
                    continue;
                }
                let (_, snapshot) = site.records.linked_snapshot()?;
                if !site.records.attempt.is_some_and(|a| {
                    a["state"] == "published" && a["verification"]["publicConfirmed"] == true
                }) {
                    continue;
                }
                let mut named = items(&snapshot["website"], "namedGalleries")?
                    .iter()
                    .filter(|g| g["id"] == key);
                let Some(live) = named.next() else { continue };
                if named.next().is_some() {
                    return Err(InvalidInput);
                }
                let version = fingerprint(live);
                let ids = items(live, "publicationIds")?
                    .iter()
                    .map(|v| v.as_str().ok_or(InvalidInput))
                    .collect::<Result<HashSet<_>>>()?;
                let selected = data
                    .works
                    .iter()
                    .map(|v| field(v, "workId"))
                    .collect::<Result<HashSet<_>>>()?;
                for p in items(snapshot, "galleries")? {
                    let work = field(p, "workId")?;
                    let publication = field(p, "publicationId")?;
                    if selected.contains(work) && ids.contains(publication) {
                        add(
                            work,
                            publication,
                            &p["revision"],
                            &version,
                            field(live, "access")?,
                        )?;
                    }
                }
            } else {
                let mut expected = gallery.clone();
                let mut publications = Vec::new();
                let mut seen = HashSet::new();
                for raw in items(gallery, "publicationIds")? {
                    let publication = identity(raw.as_str().ok_or(InvalidInput)?)?;
                    if seen.insert(publication.to_owned()) {
                        publications.push(publication.to_owned())
                    }
                }
                let mut works = Vec::new();
                for w in data.works {
                    let work = field(w, "workId")?;
                    let publication = format!(
                        "website-work-{}",
                        fingerprint(&json!([self.tenant, work, destination]))
                    );
                    if seen.insert(publication.clone()) {
                        publications.push(publication.clone())
                    }
                    works.push((work, publication, &w["revision"]));
                }
                expected["publicationIds"] = json!(publications);
                let version = fingerprint(&expected);
                for (work, publication, rev) in works {
                    add(work, &publication, rev, &version, field(gallery, "access")?)?;
                }
            }
        }
        Ok(())
    }
}
