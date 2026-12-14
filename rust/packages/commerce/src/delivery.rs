use super::*;

pub(super) fn queue(
    tx: &impl Transaction,
    scope: &V,
    kind: &str,
    reference: &str,
    id: &str,
    now: &str,
) -> Result<()> {
    if tx.get("job", id)?.is_none() {
        tx.insert("job",&extend(base(scope,id,now),json!({"kind":kind,"referenceId":reference,"state":"pending","attempts":0,"dueAt":now})),None)?;
    }
    Ok(())
}
pub(super) fn queue_roles(
    tx: &impl Transaction,
    scope: &V,
    customer: &str,
    now: &str,
) -> Result<()> {
    let owned = |r: &V| r["customerId"] == customer && same(r, scope);
    if tx
        .list("entitlement")?
        .iter()
        .any(|g| owned(g) && g["benefit"]["type"] == "discord_role")
        || tx.list("discordRole")?.iter().any(owned)
    {
        queue(
            tx,
            scope,
            "discord",
            customer,
            &Uuid::new_v4().to_string(),
            now,
        )?;
    }
    Ok(())
}
