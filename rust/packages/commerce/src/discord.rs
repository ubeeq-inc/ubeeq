//! Role convergence. The host holds a durable connection lock across member
//! lookup, intent persistence, provider validation, mutation and observation.
use super::*;
use member::session::customer_profile::{Ephemeral, Erasure};
use std::collections::BTreeMap;

fn role_grant(row: &V) -> bool {
    row["benefit"]["type"] == "discord_role"
}

/// Schedule one comparison per scope per quarter hour. Expired grants also
/// need a comparison if this quarter's job already ran before expiration.
pub fn schedule(tx: &impl Transaction, now: OffsetDateTime, limit: usize) -> Result<usize> {
    let at = stamp(now)?;
    let mut scopes = BTreeMap::new();
    let mut count = 0;
    for r in tx
        .list("discordRole")?
        .into_iter()
        .chain(tx.list("entitlement")?.into_iter().filter(role_grant))
    {
        if count >= limit {
            return Ok(count);
        }
        if role_grant(&r) && !active(&r, &at)? {
            if r["state"] == "active" && r["endsAt"].as_str().is_some_and(|end| end <= at.as_str())
            {
                let mut expired = r.clone();
                expired["state"] = json!("revoked");
                tx.update("entitlement", &expired)?;
                if let Some(customer) = r["customerId"].as_str() {
                    delivery::queue_roles(tx, &expired, customer, &at)?;
                }
                count += 1;
            }
            continue;
        }
        let Some(customer) = r["customerId"].as_str() else {
            continue;
        };
        let window = key(json!([
            "discord-converge",
            r["ownerId"],
            r["environment"],
            customer,
            now.unix_timestamp().div_euclid(900)
        ]));
        scopes.insert(window, r);
    }
    for (window, row) in scopes {
        if count >= limit {
            break;
        }
        let id = key(json!([
            "job",
            tx.deployment(),
            row["ownerId"],
            row["environment"],
            "discord",
            window
        ]));
        if tx.get("job", &id)?.is_none() {
            delivery::queue(tx, &row, "discord", string(&row["customerId"])?, &id, &at)?;
            count += 1;
        }
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Target {
    guild: String,
    role: String,
    user: String,
}
impl Target {
    fn new(row: &V, user: &str) -> Result<Self> {
        let guild = string(&row["guildId"])?;
        let role = string(&row["roleId"])?;
        if [guild, role, user]
            .iter()
            .any(|v| v.is_empty() || v.len() > 22 || !v.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            guild: guild.into(),
            role: role.into(),
            user: user.into(),
        })
    }
    pub fn guild_user_role(&self) -> (&str, &str, &str) {
        (&self.guild, &self.user, &self.role)
    }
    /// Use the live lock namespace even for sandbox jobs, as in the original worker.
    pub fn lock_owner(&self) -> String {
        format!(
            "discord-role-{}",
            key(json!([self.guild, self.role, self.user]))
        )
    }
    fn matches(&self, r: &V) -> bool {
        r["guildId"] == self.guild && r["roleId"] == self.role
    }
    fn desired(&self, tx: &impl Transaction, at: &str) -> Result<bool> {
        for g in tx.list("entitlement")? {
            if role_grant(&g) && self.matches(&g["benefit"]) && active(&g, at)? {
                if let Some(customer) = g["customerId"].as_str()
                    && tx
                        .get("customer", customer)?
                        .is_some_and(|c| c["discordUserId"] == self.user && c["erasedAt"].is_null())
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Add,
    Remove,
    Keep,
    NeedsMembership,
}
struct Job {
    row: V,
    targets: Vec<Target>,
}
struct Intent {
    role: V,
    change: Change,
}
impl Intent {
    pub fn change(&self) -> Change {
        self.change
    }
}
fn claim(tx: &impl Transaction, worker: &str, now: OffsetDateTime) -> Result<Option<Job>> {
    let Some(row) = delivery::claim(tx, worker, now, |r| r["kind"] == "discord")? else {
        return Ok(None);
    };
    let customer = string(&row["referenceId"])?;
    let owned = |r: &V| same(r, &row) && r["customerId"] == customer;
    let mut targets = std::collections::BTreeSet::new();
    let at = stamp(now)?;
    if let Some(c) = tx.get("customer", customer)?
        && c["erasedAt"].is_null()
        && let Some(user) = c["discordUserId"].as_str()
    {
        for g in tx.list("entitlement")? {
            if owned(&g) && role_grant(&g) && active(&g, &at)? {
                targets.insert(Target::new(&g["benefit"], user)?);
            }
        }
    }
    for r in tx.list("discordRole")? {
        if owned(&r) {
            targets.insert(Target::new(&r, string(&r["discordUserId"])?)?);
        }
    }
    Ok(Some(Job {
        row,
        targets: targets.into_iter().collect(),
    }))
}
impl Job {
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }
    /// None means the provider confirmed the user is absent. Lookup failures
    /// must retry the job without recording a negative membership observation.
    pub fn prepare(
        &self,
        tx: &impl Transaction,
        t: &Target,
        member: Option<bool>,
        now: OffsetDateTime,
    ) -> Result<Intent> {
        let job = &self.row;
        delivery::current(tx, job, now)?;
        if !self.targets.contains(t) {
            return Err(Error::ForeignScope);
        }
        let at = stamp(now)?;
        let id = key(json!([
            "discord-role",
            job["ownerId"],
            job["environment"],
            job["referenceId"],
            t.guild,
            t.role,
            t.user
        ]));
        let actual = member.unwrap_or(false);
        let managed = tx.list("discordRole")?.iter().any(|r| {
            t.matches(r)
                && r["discordUserId"] == t.user
                && r["managed"] == true
                && r["preexisting"] == false
        });
        let desired = t.desired(tx, &at)?;
        let old = tx.get("discordRole", &id)?;
        let mut role=old.clone().unwrap_or_else(||extend(base(job,&id,&at),json!({"customerId":job["referenceId"],"discordUserId":t.user,"guildId":t.guild,"roleId":t.role,"managed":managed,"preexisting":actual&&!managed})));
        if !same(&role, job)
            || role["customerId"] != job["referenceId"]
            || role["discordUserId"] != t.user
            || !t.matches(&role)
        {
            return Err(Error::ForeignScope);
        }
        let change = match (member, desired) {
            (None, true) => Change::NeedsMembership,
            (Some(false), true) => Change::Add,
            (Some(true), false)
                if (managed || role["managed"] == true) && role["preexisting"] == false =>
            {
                Change::Remove
            }
            _ => Change::Keep,
        };
        if managed || change == Change::Add {
            role["managed"] = json!(true);
        }
        role["desired"] = json!(desired);
        role["actual"] = json!(actual);
        role["status"] = json!(if change == Change::NeedsMembership {
            "needs_membership"
        } else {
            "pending"
        });
        if old.is_some() {
            tx.update("discordRole", &role)?
        } else {
            tx.insert("discordRole", &role, None)?
        }
        Ok(Intent { role, change })
    }
    /// Re-read grants after the provider call. Unknown writes are conflicts and
    /// require a fresh lookup before the next attempt.
    pub fn observe(
        &self,
        tx: &impl Erasure,
        intent: &Intent,
        success: bool,
        now: OffsetDateTime,
    ) -> Result<()> {
        delivery::current(tx, &self.row, now)?;
        let mut role = intent.role.clone();
        let id = string(&role["id"])?.to_owned();
        if !same(&self.row, &role)
            || self.row["referenceId"] != role["customerId"]
            || tx.get("discordRole", &id)?.as_ref() != Some(&role)
        {
            return Err(Error::StaleRevision);
        }
        let at = stamp(now)?;
        if intent.change == Change::NeedsMembership {
            return Err(Error::InvalidRecord);
        }
        if !success {
            role["status"] = json!("conflict");
            role["lastError"] = json!("discord_delivery_conflict");
            tx.update("discordRole", &role)?;
            return tx.insert("audit",&extend(base(&role,&Uuid::new_v4().to_string(),&at),json!({"actorId":"worker","action":"discord.conflict","resourceId":id,"reason":"discord_delivery_conflict"})),None);
        }
        let t = Target::new(&role, string(&role["discordUserId"])?)?;
        let desired = t.desired(tx, &at)?;
        if matches!(intent.change, Change::Add | Change::Remove) {
            role["actual"] = json!(intent.change == Change::Add);
        }
        role["desired"] = json!(desired);
        role["status"] = json!("delivered");
        role.as_object_mut()
            .ok_or(Error::InvalidRecord)?
            .remove("lastError");
        tx.update("discordRole", &role)?;
        let customer = string(&role["customerId"])?;
        if role["actual"] != desired
            && (desired || role["managed"] == true && role["preexisting"] == false)
        {
            delivery::queue_roles(tx, &role, customer, &at)?;
        } else if tx
            .get("customer", customer)?
            .is_some_and(|c| !c["erasedAt"].is_null())
        {
            tx.remove_ephemeral(Ephemeral::DiscordRole, &id)?;
        }
        Ok(())
    }
    pub fn finish(
        &self,
        tx: &impl Transaction,
        now: OffsetDateTime,
        error: Option<Failure>,
        retry_seconds: u32,
    ) -> Result<()> {
        delivery::finish_after(
            tx,
            &self.row,
            now,
            error.map(|e| match e {
                Failure::Membership => "discord_membership_required",
                Failure::Conflict => "discord_delivery_conflict",
                Failure::Unavailable => "discord_unavailable",
                Failure::RateLimited => "discord_rate_limited",
                Failure::Permissions => "discord_permissions_required",
                Failure::Invalid => "discord_invalid_response",
                Failure::BotMissing => "discord_bot_not_installed",
                Failure::ManageRoles => "discord_manage_roles_required",
                Failure::Hierarchy => "discord_role_hierarchy_conflict",
            }),
            retry_seconds,
        )
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Membership,
    Conflict,
    Unavailable,
    RateLimited,
    Permissions,
    Invalid,
    BotMissing,
    ManageRoles,
    Hierarchy,
}

/// Lock the supplied owner in the deployment's live connection namespace.
/// The guard must fence writes and remain held until dropped.
pub trait Provider {
    type Guard<'a>: Locked
    where
        Self: 'a;
    fn lock(&mut self, owner: &str) -> Result<Self::Guard<'_>>;
}
pub type Reply<T> = std::result::Result<T, (Failure, u32)>;
pub trait Locked {
    /// Return None only for confirmed non-membership. Errors carry retry seconds.
    fn member(&mut self, target: &Target) -> Reply<Option<bool>>;
    /// Revalidate bot permissions and role hierarchy before an idempotent write.
    /// Return retry seconds for any failure, including an ambiguous response.
    fn validate_and_set(&mut self, target: &Target, present: bool) -> Reply<()>;
}
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Idle,
    Delivered,
    Retry(Failure),
}

/// Process one leased job. Storage failures leave it recoverable by lease expiry.
pub fn tick<R: member::Repository>(
    repo: &mut R,
    provider: &mut impl Provider,
    worker: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Outcome>
where
    for<'a> R::Tx<'a>: Erasure,
{
    Ok(run_next(repo, provider, worker, clock)?.map_or(Outcome::Idle, |(_, v)| v))
}

/// Report the identifier that was actually claimed, including a scheduled retry.
/// Never infer the job ID from an earlier queue observation.
pub fn run_next<R: member::Repository>(
    repo: &mut R,
    provider: &mut impl Provider,
    worker: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Option<(String, Outcome)>>
where
    for<'a> R::Tx<'a>: Erasure,
{
    let Some(job) = repo.transaction(|tx| claim(tx, worker, clock()))? else {
        return Ok(None);
    };
    let id = string(&job.row["id"])?.to_owned();
    let mut failure = None;
    let mut wait = 0;
    for target in job.targets() {
        let mut lock = provider.lock(&target.lock_owner())?;
        let member = match lock.member(target) {
            Ok(m) => m,
            Err((reason, seconds)) => {
                failure = Some(reason);
                wait = seconds;
                break;
            }
        };
        let intent = repo.transaction(|tx| job.prepare(tx, target, member, clock()))?;
        let result = match intent.change() {
            Change::NeedsMembership => {
                failure = Some(Failure::Membership);
                break;
            }
            Change::Keep => Ok(()),
            Change::Add | Change::Remove => {
                lock.validate_and_set(target, intent.change() == Change::Add)
            }
        };
        repo.transaction(|tx| job.observe(tx, &intent, result.is_ok(), clock()))?;
        if let Err((reason, seconds)) = result {
            failure = Some(reason);
            wait = seconds;
            break;
        }
    }
    repo.transaction(|tx| job.finish(tx, clock(), failure, wait))?;
    Ok(Some((
        id,
        failure.map_or(Outcome::Delivered, Outcome::Retry),
    )))
}

/// A deployment-bound lock source paired with the repository used for tick.
pub trait Locks {
    type Guard: Lease;
    fn acquire_role(&self, owner: &str) -> Result<Self::Guard>;
}
pub trait Lease {
    fn verify(&self) -> Result<()>;
}
