use super::*;
impl Scope<'_> {
    pub(super) fn galleries(
        &self,
        out: &mut Selected,
        mode: Mode,
        data: &Inventory<'_>,
        publications: &Publications<'_>,
    ) -> Result<()> {
        let mut accounts = HashMap::new();
        for a in data.accounts {
            if a.get("tenantId").is_some_and(|v| v != self.tenant)
                || accounts
                    .insert(field(a, "externalAccountId")?, *a)
                    .is_some()
            {
                return Err(InvalidInput);
            }
        }
        let mut remote = HashMap::<_, Vec<_>>::new();
        for p in data.remote_publications {
            if p["syncStatus"] == "deleted" {
                continue;
            }
            if p.get("tenantId").is_some_and(|v| v != self.tenant) {
                return Err(InvalidInput);
            }
            remote
                .entry((field(p, "externalAccountId")?, field(p, "assetId")?))
                .or_default()
                .push(*p);
        }
        for m in items(data.organization, "mappings")? {
            if m["enabled"] != true || m["collectionId"] != self.collection["collectionId"] {
                continue;
            }
            let connection = field(m, "accountId")?;
            let Some(account) = accounts.get(connection) else {
                continue;
            };
            let gallery = field(m, "remoteGalleryId")?;
            let provider = field(account, "platform")?;
            let target = json!({"provider":provider,"connectionId":connection,"accountId":field(account,"externalUserId")?,"targetId":gallery,"postType":"gallery"});
            let mut selections = HashMap::new();
            for choice in items(m, "selections")? {
                let id = field(choice, "workId")?;
                if selections.insert(id, choice).is_some() {
                    return Err(InvalidInput);
                }
            }
            for w in data.works {
                let id = field(w, "workId")?;
                if m["scope"] == "selected" && !selections.contains_key(id) {
                    continue;
                }
                let local = publications
                    .get(id)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|v| {
                        v["integrationAccountId"] == connection && v["destination"] == provider
                    })
                    .collect::<Vec<_>>();
                let previous = remote.get(&(connection, id)).map_or(&[][..], Vec::as_slice);
                if mode == Mode::Baseline
                    && !previous.iter().any(|p| {
                        p["syncStatus"] == "active" && observations::gallery::placed(p, gallery)
                    })
                {
                    continue;
                }
                let publication = match selections.get(id).filter(|s| !s["publicationId"].is_null())
                {
                    Some(selection) => field(selection, "publicationId")?.to_owned(),
                    None => match (local.as_slice(), previous) {
                        ([one], _) => field(one, "publicationId")?.into(),
                        (_, [one]) => field(one, "externalPublicationId")?.into(),
                        _ => format!("unresolved:{}:{id}", field(m, "id")?),
                    },
                };
                let content = if mode == Mode::Baseline {
                    local_revision(
                        local
                            .into_iter()
                            .find(|v| v["publicationId"] == publication),
                    )?
                } else {
                    revision(&w["revision"])?
                };
                out.add(json!({"publicationId":publication,"workId":id,"target":target,"contentRevision":content,
                    "collectionRevision":revision(&m["generation"])?,"placementId":gallery,"audience":field(m,"audience")?,"required":true,"kind":"external_gallery"}))?;
            }
        }
        Ok(())
    }
}
