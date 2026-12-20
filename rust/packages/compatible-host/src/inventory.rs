use crate::{Error, Host};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ubeeq_ecmascript_date::{Utc, parse};

const MAX_CURSOR: usize = 4096;

#[derive(Clone, Copy)]
pub struct Target<'a> {
    instance: &'a str,
    account: &'a str,
    space: &'a str,
    tenant: &'a str,
}

impl Host {
    /// The host authenticates the account and checks current management
    /// authority, the home cell and export policy before exposing a target.
    /// Neither query parameters nor a cursor can supply the tenant or actor.
    pub fn target<'a>(
        &'a self,
        tenant: &'a str,
        account: &'a str,
        space: &'a str,
    ) -> Result<Target<'a>, Error> {
        if tenant.is_empty() || account.is_empty() {
            return Err(Error::Configuration);
        }
        if space.is_empty() || space.encode_utf16().count() > 500 {
            return Err(Error::Space);
        }
        Ok(Target {
            instance: self.instance_id(),
            tenant,
            account,
            space,
        })
    }
}

/// The position is the last **evaluated** Work, possibly a tombstone.
/// A continuation is an address within one target, never a grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    work_id: String,
    updated_at: String,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.encode_utf16().count() <= 500 && !s.bytes().any(|v| v < 32)
}

impl Position {
    pub fn new(work_id: &str, updated_at: &str) -> Result<Self, Error> {
        if !valid_id(work_id)
            || updated_at.encode_utf16().count() > 100
            || updated_at.bytes().any(|v| v < 32 || v == b'#')
            || parse(updated_at, &Utc).is_none()
        {
            return Err(Error::InvalidPage);
        }
        Ok(Self {
            work_id: work_id.to_owned(),
            updated_at: updated_at.to_owned(),
        })
    }
    pub fn work_id(&self) -> &str {
        &self.work_id
    }
    pub fn updated_at(&self) -> &str {
        &self.updated_at
    }
    pub fn sort_key(&self) -> String {
        format!("WORK#{}#{}", self.updated_at, self.work_id)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPosition {
    work_id: String,
    updated_at: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cursor<P> {
    v: u8,
    instance_id: String,
    account_id: String,
    space_id: String,
    after: P,
}

pub struct PageRequest<'a> {
    target: Target<'a>,
    limit: usize,
    after: Option<Position>,
}

impl<'a> Target<'a> {
    pub fn capabilities(&self) -> Value {
        json!({"instanceId":self.instance,"remoteAccountId":self.account,
              "remoteSpaceId":self.space,"capabilities":["inventory.read"]})
    }

    fn decode(&self, token: &str) -> Result<Position, Error> {
        if token.is_empty() || token.len() > MAX_CURSOR {
            return Err(Error::InvalidPage);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| Error::InvalidPage)?;
        let cursor: Cursor<RawPosition> =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidPage)?;
        if cursor.v != 1
            || cursor.instance_id != self.instance
            || cursor.account_id != self.account
            || cursor.space_id != self.space
        {
            return Err(Error::InvalidPage);
        }
        Position::new(&cursor.after.work_id, &cursor.after.updated_at)
    }

    /// Hosts must reject repeated scalar parameters before calling this.
    pub fn request(
        self,
        limit: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<PageRequest<'a>, Error> {
        let limit = match limit {
            None => 50,
            Some(s)
                if s.len() <= 3 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()) =>
            {
                s.parse::<usize>()
                    .ok()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or(Error::InvalidPage)?
            }
            _ => return Err(Error::InvalidPage),
        };
        let after = cursor.map(|token| self.decode(token)).transpose()?;
        Ok(PageRequest {
            target: self,
            limit,
            after,
        })
    }

    fn encode(&self, next: &Position) -> Result<String, Error> {
        let cursor = Cursor {
            v: 1,
            instance_id: self.instance.to_owned(),
            account_id: self.account.to_owned(),
            space_id: self.space.to_owned(),
            after: next,
        };
        let token =
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).map_err(|_| Error::InvalidRecord)?);
        if token.len() > MAX_CURSOR {
            return Err(Error::InvalidRecord);
        }
        Ok(token)
    }
}

impl PageRequest<'_> {
    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn after(&self) -> Option<&Position> {
        self.after.as_ref()
    }

    /// Supply authoritative Works from this tenant and home. Recheck the
    /// actor and policy for those Works before sending the projected page.
    pub fn project(&self, rows: &[Value], next: Option<&Position>) -> Result<Value, Error> {
        if rows.len() > self.limit || next.is_some_and(|n| Some(n) == self.after()) {
            return Err(Error::InvalidRecord);
        }
        let target = self.target;
        let mut items = Vec::new();
        for row in rows {
            if row["tenantId"] != target.tenant
                || row["creatorId"] != target.space
                || row["status"] == "deleted"
            {
                continue;
            }
            let field = |k: &str| row[k].as_str().ok_or(Error::InvalidRecord);
            let id = field("workId")?;
            let updated = field("updatedAt")?;
            if !valid_id(id) || updated.is_empty() {
                return Err(Error::InvalidRecord);
            }
            let revision = row["revision"]
                .as_u64()
                .filter(|v| *v <= 9007199254740991)
                .ok_or(Error::InvalidRecord)?;
            items.push(
                json!({"workId":id,"revision":revision.to_string(),"title":field("title")?,
             "kind":field("kind")?,"status":field("status")?,"updatedAt":updated}),
            );
        }
        let mut value = json!({"instanceId":target.instance,"remoteAccountId":target.account,"remoteSpaceId":target.space,"items":items});
        if let Some(next) = next {
            value["nextCursor"] = Value::String(target.encode(next)?);
        }
        Ok(value)
    }
}
