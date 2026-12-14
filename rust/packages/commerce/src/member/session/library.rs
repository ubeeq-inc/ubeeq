//! Authenticate before external preparation and again in the transaction
//! that claims gifts and returns private customer records.
use super::recovery::Actor;
use super::*;
pub enum View {
    History,
    Access,
}

pub fn read(
    repo: &mut impl Repository,
    config: &Config<'_>,
    actor: Actor<'_>,
    view: View,
    source: &mut impl refresh::CollectionSource,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<V> {
    let (subject, offers) = repo.transaction(|tx| {
        let at = clock();
        let row = actor.customer(tx, config, at, None)?;
        let subject = string(&row["subjectId"])?;
        Ok((subject.to_owned(), refresh::candidates(tx, subject, at)?))
    })?;
    refresh::run(repo, offers, source, &clock)?;
    repo.transaction(|tx| {
        let at = clock();
        actor.customer(tx, config, at, Some(&subject))?;
        match view {
            View::History => crate::history(tx, &subject, at),
            View::Access => crate::my_access(tx, &subject, at),
        }
    })
}
