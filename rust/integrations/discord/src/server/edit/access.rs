use super::*;
const VIEW: u128 = 1 << 10;
const ADMIN: u128 = 1 << 3;

pub(super) fn same(a: &[Overwrite], b: &[Overwrite]) -> bool {
    let sorted = |rows: &[Overwrite]| {
        let mut sorted = rows.to_vec();
        sorted.sort_by_cached_key(|o| (o.id.clone(), o.member));
        sorted
    };
    a.len() == b.len() && sorted(a) == sorted(b)
}

fn view(rows: &mut Vec<Overwrite>, id: &str, member: bool, grant: bool) {
    let index = rows
        .iter()
        .position(|r| r.id == id && r.member == member)
        .unwrap_or_else(|| {
            rows.push(Overwrite {
                id: id.to_owned(),
                member,
                allow: 0,
                deny: 0,
            });
            rows.len() - 1
        });
    let row = &mut rows[index];
    if grant {
        row.allow |= VIEW;
        row.deny &= !VIEW;
    } else {
        row.allow &= !VIEW;
        row.deny |= VIEW;
    }
}

impl Directory<'_> {
    pub(super) async fn visibility(
        &self,
        guild: &str,
        visibility: Visibility<'_>,
        existing: &[Overwrite],
    ) -> Result<Vec<Overwrite>, ReviewError> {
        let mut rows = existing.to_vec();
        for row in &mut rows {
            row.allow &= !VIEW;
            if matches!(visibility, Visibility::ServerDefault) {
                row.deny &= !VIEW;
            }
        }
        if let Visibility::Restricted(ids) = visibility {
            let mut seen = BTreeSet::new();
            if ids.len() > 90
                || ids.iter().any(|id| {
                    !snowflake(id)
                        || id == guild
                        || id.contains(self.transport.token)
                        || !seen.insert(id)
                })
            {
                return Err(ReviewError::Invalid);
            }
            if !ids.is_empty() {
                let roles = self.roles(guild).await?;
                if ids.iter().any(|id| {
                    !roles
                        .iter()
                        .any(|r| r.id == *id && !r.managed && r.permissions & ADMIN == 0)
                }) {
                    return Err(ReviewError::Invalid);
                }
            }
            view(&mut rows, guild, false, false);
            for role in ids {
                view(&mut rows, role, false, true);
            }
            view(&mut rows, &self.identity.bot_user_id, true, true);
        }
        rows.retain(|r| r.allow != 0 || r.deny != 0);
        if rows.len() > 100 {
            return Err(ReviewError::Invalid);
        }
        Ok(rows)
    }
}
