use super::*;

fn distinct(values: impl IntoIterator<Item = Value>) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    let mut ordered = vec![];
    for v in values {
        if seen.insert(text(&v)?.to_owned()) {
            ordered.push(v)
        }
    }
    Ok(ordered)
}

fn prepend(current: &mut Value, reference: Value) -> Result<()> {
    let units = current["units"].as_array_mut().ok_or(InvalidInput)?;
    units.retain(|v| v["id"] != reference["id"]);
    units.insert(0, reference);
    Ok(())
}

fn changes(snapshot: &Value, ids: Vec<Value>) -> Result<Value> {
    let mut next = snapshot["changes"].clone();
    let additions = list(&next["additions"])?;
    let fresh = ids
        .iter()
        .filter(|v| !additions.contains(v))
        .cloned()
        .collect::<Vec<_>>();
    let all = distinct(additions.iter().cloned().chain(ids))?;
    if !fresh.is_empty() {
        next["state"] = json!("draft")
    }
    if next["primaryId"].is_null() {
        let primary = list(&snapshot["objects"])?
            .iter()
            .find(|o| o["role"] == "cover" && o["result"].is_null());
        if let Some(cover) = primary
            && snapshot["entry"]["target"]["kind"] == "work"
        {
            next["primaryId"] = cover["id"].clone();
        } else {
            next.as_object_mut()
                .ok_or(InvalidInput)?
                .remove("primaryId");
        }
    }
    next["additions"] = Value::Array(all);
    next["orderedIds"] = Value::Array(distinct(
        list(&next["orderedIds"])?.iter().cloned().chain(fresh),
    )?);
    Ok(next)
}

fn organize(
    view: &impl View,
    snapshot: &Value,
    current: &mut Value,
    ids: &[Value],
    at: &str,
) -> Result<Value> {
    let id = fingerprint(&json!([snapshot["id"], "collection"]))[..40].to_owned();
    let title = text(&snapshot["title"])?;
    let kind = text(&snapshot["collectionType"])?;
    let scope = view.scope();
    let mut cover = None;
    let mut members = vec![];
    for (position, work_id) in ids.iter().enumerate() {
        let work = view
            .read(Record::Work, identifier(text(work_id)?)?)?
            .ok_or(Error::NotFound)?;
        require(
            scoped(view, &work)
                && work["workId"] == *work_id
                && !matches!(work["status"].as_str(), Some("archived" | "deleted"))
                && work["archivedAt"].is_null()
                && work["deletedAt"].is_null(),
        )?;
        if cover.is_none()
            && snapshot["settings"]["structure"]["cover"] == "first_eligible_image"
            && matches!(work["kind"].as_str(), Some("image" | "gallery"))
            && work["primaryAssetId"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        {
            cover = Some(work["primaryAssetId"].clone());
        }
        members.push(json!({"collectionId":id,"workId":work_id,"position":position,"addedAt":at}));
    }
    let (mut row, previous) = if let Some(row) = view.read(Record::Collection, &id)? {
        require(scoped(view, &row) && row["collectionId"] == id && row["status"] == "draft")?;
        let previous = revision(row.get("revision").unwrap_or(&json!(0)))?;
        if let Some(expected) = list(&current["units"])?.iter().find(|u| u["id"] == id) {
            require(expected["revision"] == previous)?;
        }
        (row, previous)
    } else {
        let slug = assemble::slug(title, "collection", &id);
        (
            json!({"collectionId":id,"tenantId":scope.tenant,"creatorId":scope.creator,"slug":slug,"slugHistory":[slug],
            "status":"draft","visibility":"private","createdAt":at}),
            0,
        )
    };
    row["title"] = json!(title);
    row["type"] = json!(kind);
    row["category"] = json!(if snapshot["settings"]["access"] == "premium" {
        "premium"
    } else {
        "free_preview"
    });
    row["updatedAt"] = json!(at);
    row["revision"] = json!(next_revision(&json!(previous))?);
    row.as_object_mut()
        .ok_or(InvalidInput)?
        .remove("coverAssetId");
    if let Some(asset) = cover {
        row["coverAssetId"] = asset;
    }
    let mut state = view.organization()?;
    let expected = revision(&state["revision"])?;
    state["revision"] = json!(next_revision(&state["revision"])?);
    prepend(
        current,
        json!({"kind":"collection","id":id,"revision":row["revision"]}),
    )?;
    Ok(
        json!({"tenantId":scope.tenant,"creatorId":scope.creator,"expectedRevision":expected,"state":state,
        "collection":row,"expectedCollectionRevision":previous,"members":members}),
    )
}

pub(super) fn complete(
    view: &impl View,
    snapshot: &Value,
    mut current: Value,
    work_ids: Vec<String>,
    completion: &str,
    at: &str,
    writes: &mut Vec<Write>,
) -> Result<Value> {
    let selected = &snapshot["entry"]["target"];
    let ids = distinct(work_ids.into_iter().map(Value::String))?;
    if !selected.is_null() {
        target(view, selected)?;
        current["changes"] = changes(snapshot, ids.clone())?;
        prepend(&mut current, selected.clone())?;
    } else if snapshot["arrangement"] == "collection" {
        writes.push(Write::Organize {
            input: organize(view, snapshot, &mut current, &ids, at)?,
        })
    }
    if !current["hierarchy"].is_null() {
        let objects = list(&current["objects"])?;
        let children = list(&current["hierarchy"]["children"])?
            .iter()
            .filter(|child| {
                !objects.iter().any(|o| {
                    o["role"] == "excluded" && o["existingCollection"]["id"] == child["id"]
                })
            })
            .cloned()
            .collect();
        current["hierarchy"]["children"] = Value::Array(children);
        if current["hierarchy"]["state"] == "draft" && current["changes"].is_null() {
            let parent = list(&current["units"])?
                .iter()
                .find(|u| u["kind"] == "collection")
                .ok_or(RevisionConflict)?;
            current["changes"] = json!({"id":format!("changes-{}",text(&current["id"])?),"target":parent,
                "orderedIds":ids,"additions":[],"replacements":[],"state":"draft"});
        }
    }
    current["state"] = json!("draft");
    current["checkpoint"] = json!("review");
    progress::checkpoint(&mut current, completion, at)?;
    validation::draft(&current)?;
    view.validate(&current)?;
    if serde_json::to_vec(&current)
        .map_err(|_| InvalidInput)?
        .len()
        > 180000
    {
        return Err(InvalidInput);
    }
    Ok(current)
}
