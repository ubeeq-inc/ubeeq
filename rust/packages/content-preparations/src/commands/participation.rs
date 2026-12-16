//! Plan a scoped replacement of the retained Work discovery record.
//! Participation is independent of publication, visibility and feed ranking.
use super::blocks::trim;
use crate::{Error, Result, Scope, Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The canonical Work participation states. Eligibility alone is not consent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    None,
    Eligible,
    OptedIn,
    Removed,
}

impl State {
    fn requested(body: &Value) -> Self {
        match body["state"].as_str() {
            Some("opted_in") => Self::OptedIn,
            Some("eligible") => Self::Eligible,
            Some("removed") => Self::Removed,
            // The retained PUT treats an absent or unknown state as withdrawal.
            _ => Self::None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Eligible => "eligible",
            Self::OptedIn => "opted_in",
            Self::Removed => "removed",
        }
    }
}

/// Trusted context for an authenticated edit. The store must resolve the
/// canonical Work inside this home cell and fence the lookup through commit.
#[derive(Clone, Copy, Debug)]
pub struct Edit<'a> {
    pub scope: Scope<'a>,
    pub actor: &'a str,
    pub work_id: &'a str,
    /// One server timestamp for this command, preserved across internal retries.
    pub at: &'a str,
}

/// Match the retained limit in UTF-16 units without producing a lone surrogate.
fn reason(text: &str) -> Option<&str> {
    let value = trim(text);
    let mut units = 0;
    for (index, ch) in value.char_indices() {
        units += ch.len_utf16();
        if units > 1000 {
            return Some(&value[..index]);
        }
    }
    (!value.is_empty()).then_some(value)
}

impl Edit<'_> {
    /// The policy must authorize the current actor for this Work and state.
    /// It owns the feature switch and publication requirements. Enlist all
    /// policy reads in the same conditional transaction as the replacement.
    /// A failed lookup or authorization must not create a participation row.
    pub fn plan(
        self,
        work: &Value,
        input: &Value,
        authorize: impl FnOnce(Self, &Value, State) -> Result<()>,
    ) -> Result<Value> {
        let Scope {
            tenant,
            creator,
            cell,
        } = self.scope;
        if [tenant, creator, cell, self.actor, self.work_id]
            .iter()
            .any(|s| trim(s).is_empty())
        {
            return Err(Error::AccessDenied);
        }
        if work["tenantId"] != tenant
            || work["creatorId"] != creator
            || work["workId"] != self.work_id
            || ["cellId", "homeCellId"]
                .iter()
                .any(|key| work.get(key).is_some_and(|id| id != cell))
        {
            return Err(Error::NotFound);
        }
        OffsetDateTime::parse(self.at, &Rfc3339).map_err(|_| Error::InvalidInput)?;
        let state = State::requested(input);
        authorize(self, work, state)?;
        let mut record = json!({
            "workId":self.work_id, "tenantId":tenant, "creatorId":creator, "state":state.name()
        });
        match state {
            State::OptedIn => record["optedInAt"] = json!(self.at),
            State::None => record["withdrawnAt"] = json!(self.at),
            State::Removed => {
                record["removedAt"] = json!(self.at);
                if let Some(text) = input["reason"].as_str().and_then(reason) {
                    record["removalReason"] = json!(text);
                }
            }
            State::Eligible => {}
        }
        record["updatedAt"] = json!(self.at);
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-08-14T09:01:02.003Z";

    fn edit() -> Edit<'static> {
        Edit {
            scope: Scope {
                tenant: "t",
                creator: "c",
                cell: "a",
            },
            actor: "editor",
            work_id: "work",
            at: NOW,
        }
    }

    fn work() -> Value {
        json!({"tenantId":"t","creatorId":"c","workId":"work","homeCellId":"a"})
    }

    #[test]
    fn replacements_bind_scope_and_only_the_current_transition() {
        for (requested, state, field) in [
            ("opted_in", State::OptedIn, Some("optedInAt")),
            ("eligible", State::Eligible, None),
            ("removed", State::Removed, Some("removedAt")),
            ("none", State::None, Some("withdrawnAt")),
            ("unknown", State::None, Some("withdrawnAt")),
        ] {
            let input = json!({"state":requested,"reason":"  reason  ","workId":"other","creatorId":"other",
                "tenantId":"other","actor":"other","updatedAt":"then","removedAt":"then"});
            let mut expected = json!({"workId":"work","tenantId":"t","creatorId":"c","state":state.name(),"updatedAt":NOW});
            if let Some(field) = field {
                expected[field] = json!(NOW)
            }
            if state == State::Removed {
                expected["removalReason"] = json!("reason")
            }
            for _ in 0..2 {
                let actual = edit()
                    .plan(&work(), &input, |command, row, requested| {
                        assert_eq!(command.actor, "editor");
                        assert_eq!(row, &work());
                        assert_eq!(requested, state);
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(actual, expected);
            }
            assert_eq!(
                edit().plan(&work(), &input, |_, _, _| Err(Error::AccessDenied)),
                Err(Error::AccessDenied)
            );
        }
    }

    #[test]
    fn missing_state_withdraws_and_missing_evidence_cannot_opt_in() {
        let withdrawal = edit()
            .plan(&work(), &json!({}), |_, _, state| {
                assert_eq!(state, State::None);
                Ok(())
            })
            .unwrap();
        assert_eq!(withdrawal["withdrawnAt"], NOW);
        assert_eq!(
            edit().plan(&work(), &json!({"state":"opted_in"}), |_, _, _| Err(
                Error::Unavailable
            )),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn invalid_scope_and_mismatched_work_stop_before_policy() {
        for key in ["tenantId", "creatorId", "cellId", "homeCellId", "workId"] {
            let mut wrong = work();
            wrong[key] = json!("other");
            assert_eq!(
                edit().plan(&wrong, &Value::Null, |_, _, _| panic!()),
                Err(Error::NotFound)
            );
        }
        let mut no_home = edit();
        no_home.scope.cell = "";
        for command in [
            no_home,
            Edit {
                actor: " ",
                ..edit()
            },
        ] {
            assert_eq!(
                command.plan(&work(), &Value::Null, |_, _, _| panic!()),
                Err(Error::AccessDenied)
            );
        }
        assert_eq!(
            Edit {
                at: "then",
                ..edit()
            }
            .plan(&work(), &Value::Null, |_, _, _| panic!()),
            Err(Error::InvalidInput)
        );
    }

    #[test]
    fn removal_reasons_are_trimmed_bounded_and_unicode_safe() {
        let read = |reason: Value| {
            edit()
                .plan(
                    &work(),
                    &json!({"state":"removed","reason":reason}),
                    |_, _, _| Ok(()),
                )
                .unwrap()
        };
        for empty in [json!(42), Value::Null, json!(" \u{feff}\n")] {
            assert!(read(empty).get("removalReason").is_none());
        }
        let prefix = "a".repeat(999);
        assert_eq!(read(json!(format!("{prefix}🌱")))["removalReason"], prefix);
        assert_eq!(
            read(json!("🌱".repeat(510)))["removalReason"],
            "🌱".repeat(500)
        );
    }
}
