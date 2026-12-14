//! Current Cognito account and authorization-subject reads. The trusted host
//! owns the client, pool and subject-ID mode. Returned facts are not a session,
//! current repository role, accepting transaction or complete host readiness.
mod customer;
mod native;
pub use aws_sdk_cognitoidentityprovider::Client;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub name: String,
    pub message: String,
}
fn error(message: &str) -> Error {
    Error {
        name: "Error".into(),
        message: message.into(),
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
fn status_unavailable() -> Error {
    error("Cognito account status is unavailable.")
}
fn evidence_unavailable() -> Error {
    error("Cognito account evidence is unavailable.")
}
fn authorization_unavailable() -> Error {
    error("Cognito authorization evidence is unavailable.")
}

#[derive(Clone, Copy, Debug, Default)]
pub enum SubjectIdMode {
    #[default]
    LegacyUsername,
    CanonicalSub,
}
impl SubjectIdMode {
    pub fn parse(mode: Option<&str>) -> Result<Self> {
        match mode {
            None | Some("legacy_username") => Ok(Self::LegacyUsername),
            Some("canonical_sub") => Ok(Self::CanonicalSub),
            _ => Err(error(
                "Choose an explicit supported Cognito subject ID mode.",
            )),
        }
    }
}
#[derive(Clone)]
pub struct Accounts {
    client: Client,
    pool: String,
    mode: SubjectIdMode,
}
struct Current {
    account: Value,
    attributes: Vec<Value>,
    username: String,
}
struct User {
    value: Value,
    created: Timestamp,
    updated: Timestamp,
}
impl User {
    fn decode(value: Value) -> std::result::Result<Self, native::Failure> {
        let created = Timestamp::decode(value.get("UserCreateDate"))?;
        let updated = Timestamp::decode(value.get("UserLastModifiedDate"))?;
        Ok(Self {
            value,
            created,
            updated,
        })
    }
}
impl Accounts {
    pub fn new(client: Client, pool: String, mode: SubjectIdMode) -> Self {
        Self { client, pool, mode }
    }
    async fn user(&self, id: &str) -> std::result::Result<Option<User>, native::Failure> {
        match native::user(&self.client, &self.pool, id).await {
            Ok(value) => User::decode(value).map(Some),
            Err(native::Failure::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
    async fn canonical_user(&self, id: &str) -> std::result::Result<Option<User>, native::Failure> {
        if let Some(user) = self.user(id).await?
            && matches_subject(&user.value, id)?
        {
            return Ok(Some(user));
        }
        let mut cursor = None::<String>;
        let mut cursors = HashSet::new();
        let mut names = HashSet::<String>::new();
        loop {
            let page = native::users(
                &self.client,
                &self.pool,
                &format!(
                    "sub = \"{}\"",
                    id.replace('\\', "\\\\").replace('"', "\\\"")
                ),
                cursor.as_deref(),
            )
            .await?;
            let users = page["Users"]
                .as_array()
                .ok_or(native::Failure::Unavailable)?;
            for user in users {
                // Cognito's SDK decodes timestamps in inventory entries too,
                // even though only the canonical identity is interpreted here.
                Timestamp::decode(user.get("UserCreateDate"))?;
                Timestamp::decode(user.get("UserLastModifiedDate"))?;
                let attributes = &user["Attributes"];
                if !matches_attributes(attributes, id)? {
                    return Err(native::Failure::Unavailable);
                }
                let username = user["Username"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(native::Failure::Unavailable)?;
                names.insert(username.into());
            }
            if names.len() > 1 {
                return Err(native::Failure::Unavailable);
            }
            cursor = next_token(&page, "PaginationToken", &mut cursors)?;
            if cursor.is_none() {
                break;
            }
        }
        let Some(username) = names.into_iter().next() else {
            return Ok(None);
        };
        let Some(user) = self.user(&username).await? else {
            return Ok(None);
        };
        if !matches_subject(&user.value, id)? {
            return Err(native::Failure::Unavailable);
        }
        Ok(Some(user))
    }
    async fn current(&self, id: &str) -> Result<Option<Current>> {
        if id.is_empty()
            || id.encode_utf16().count() > 128
            || id
                .chars()
                .any(|c| c <= '\u{1f}' || c == '\u{7f}' || js_space(c))
        {
            return Ok(None);
        }
        let result = match self.mode {
            SubjectIdMode::LegacyUsername => self.user(id).await,
            SubjectIdMode::CanonicalSub => self.canonical_user(id).await,
        };
        let user = match result {
            Ok(Some(user)) => user,
            Ok(None) | Err(native::Failure::NotFound) => return Ok(None),
            Err(_) => return Err(status_unavailable()),
        };
        if !truthy(&user.value) {
            return Ok(None);
        }
        let username = user.value["Username"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(evidence_unavailable)?;
        let attributes = user.value["UserAttributes"]
            .as_array()
            .ok_or_else(evidence_unavailable)?;
        // Preserve the original validation order, including malformed attribute
        // failures before interpreting Enabled or account status.
        if attributes.iter().any(Value::is_null) {
            return Err(Error {
                name: "TypeError".into(),
                message: "Cannot read properties of null (reading 'Name')".into(),
            });
        }
        let subs = attributes
            .iter()
            .filter(|a| a["Name"] == "sub")
            .collect::<Vec<_>>();
        let enabled = user.value["Enabled"].as_bool();
        let status = user.value["UserStatus"].as_str();
        if subs.len() != 1
            || enabled.is_none()
            || !status.is_some_and(|v| {
                matches!(
                    v,
                    "UNCONFIRMED"
                        | "CONFIRMED"
                        | "ARCHIVED"
                        | "COMPROMISED"
                        | "RESET_REQUIRED"
                        | "FORCE_CHANGE_PASSWORD"
                        | "EXTERNAL_PROVIDER"
                )
            })
        {
            return Err(evidence_unavailable());
        }
        let sub = subs[0]["Value"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(evidence_unavailable)?;
        let customer = attributes
            .iter()
            .any(|a| a["Name"] == "custom:account_scope" && a["Value"] == "customer_account");
        if !customer && matches!(self.mode, SubjectIdMode::LegacyUsername) && username != id {
            return Err(evidence_unavailable());
        }
        let current_id = if customer || matches!(self.mode, SubjectIdMode::CanonicalSub) {
            sub
        } else {
            username
        };
        if current_id != id {
            return Ok(None);
        }
        let scopes = attributes
            .iter()
            .filter(|a| a["Name"] == "custom:account_scope")
            .collect::<Vec<_>>();
        let verified = attributes
            .iter()
            .filter(|a| a["Name"] == "email_verified")
            .collect::<Vec<_>>();
        let setup = status == Some("FORCE_CHANGE_PASSWORD")
            && scopes.len() == 1
            && scopes[0]["Value"] == "customer_account"
            && verified.len() == 1
            && verified[0]["Value"] == "true";
        let status = if status == Some("ARCHIVED") {
            "closed"
        } else if enabled == Some(false) || status == Some("COMPROMISED") {
            "suspended"
        } else if matches!(status, Some("CONFIRMED" | "EXTERNAL_PROVIDER")) || setup {
            "active"
        } else {
            "pending_verification"
        };
        Ok(Some(Current {
            account: json!({"id":id,"subjectId":id,"status":status,"createdAt":user.created.iso()?,"updatedAt":user.updated.iso()?}),
            attributes: attributes.clone(),
            username: username.into(),
        }))
    }
    pub async fn get_account(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.current(id).await?.map(|u| u.account))
    }
    pub async fn get_authorization_subject(&self, id: &str) -> Result<Option<Value>> {
        let Some(user) = self.current(id).await? else {
            return Ok(None);
        };
        if user.account["status"] != "active" {
            return Ok(None);
        }
        if user
            .attributes
            .iter()
            .any(|a| !a["Name"].is_string() || !a["Value"].is_string())
        {
            return Err(authorization_unavailable());
        }
        let attribute = |name: &str| -> Result<Option<&str>> {
            let values = user
                .attributes
                .iter()
                .filter(|a| a["Name"] == name)
                .collect::<Vec<_>>();
            if values.len() > 1 {
                return Err(authorization_unavailable());
            }
            Ok(values.first().and_then(|a| a["Value"].as_str()))
        };
        let scope = attribute("custom:account_scope")?;
        if scope.is_some_and(|s| !matches!(s, "creator_operator" | "customer_account")) {
            return Err(authorization_unavailable());
        }
        let mut roles = Vec::<String>::new();
        let mut seen = HashSet::<String>::new();
        let mut cursors = HashSet::new();
        let mut cursor = None::<String>;
        loop {
            let page = native::groups(&self.client, &self.pool, &user.username, cursor.as_deref())
                .await
                .map_err(|_| authorization_unavailable())?;
            if !matches!(page, Value::Object(_) | Value::Array(_)) {
                return Err(authorization_unavailable());
            }
            if let Some(groups) = page.get("Groups") {
                let groups = groups.as_array().ok_or_else(authorization_unavailable)?;
                for group in groups {
                    let name = group["GroupName"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(authorization_unavailable)?;
                    if seen.insert(name.into()) {
                        roles.push(name.into());
                    }
                }
            }
            cursor = next_token(&page, "NextToken", &mut cursors)
                .map_err(|_| authorization_unavailable())?;
            if cursor.is_none() {
                break;
            }
        }
        let mut subject = json!({"id":id,"emailVerified":attribute("email_verified")?==Some("true"),"accountScope":if scope==Some("customer_account") {"customer_account"} else {"creator_operator"},"roles":roles});
        if let Some(email) = attribute("email")? {
            subject["email"] = json!(email);
        }
        Ok(Some(subject))
    }
}
fn next_token(
    page: &Value,
    key: &str,
    seen: &mut HashSet<String>,
) -> std::result::Result<Option<String>, native::Failure> {
    let Some(value) = page.get(key) else {
        return Ok(None);
    };
    let token = value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(native::Failure::Unavailable)?;
    if !seen.insert(token.into()) {
        return Err(native::Failure::Unavailable);
    }
    Ok(Some(token.into()))
}
fn matches_subject(user: &Value, id: &str) -> std::result::Result<bool, native::Failure> {
    matches_attributes(&user["UserAttributes"], id)
}
fn matches_attributes(attributes: &Value, id: &str) -> std::result::Result<bool, native::Failure> {
    let Some(attributes) = attributes.as_array() else {
        return Ok(false);
    };
    if attributes.iter().filter(|a| a["Name"] == "sub").count() != 1 {
        return Ok(false);
    }
    for attribute in attributes {
        if attribute.is_null() {
            return Err(native::Failure::Unavailable);
        }
        if attribute["Name"] == "sub" {
            return Ok(attribute["Value"] == id);
        }
    }
    Ok(false)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
fn js_space(c: char) -> bool {
    matches!(c,'\u{9}'..='\u{d}'|'\u{20}'|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
enum Timestamp {
    Absent,
    Millis(i64),
    Invalid,
}
impl Timestamp {
    fn decode(value: Option<&Value>) -> std::result::Result<Self, native::Failure> {
        let Some(value) = value.filter(|v| !v.is_null()) else {
            return Ok(Self::Absent);
        };
        let seconds = match value {
            Value::Number(n) => n
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or(native::Failure::Unavailable)?,
            Value::String(s) => s
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or(native::Failure::Unavailable)?,
            Value::Object(_) if value["tag"].as_f64() == Some(1.) => number(value.get("value"))?,
            _ => return Err(native::Failure::Unavailable),
        };
        let millis = seconds * 1000.;
        let floor = millis.floor();
        let rounded = if millis - floor < 0.5 {
            floor
        } else {
            floor + 1.
        };
        Ok(
            if !rounded.is_finite() || rounded.abs() > 8_640_000_000_000_000. {
                Self::Invalid
            } else {
                Self::Millis(rounded as i64)
            },
        )
    }
    fn iso(&self) -> Result<String> {
        let millis = match self {
            Self::Absent => return Ok(String::new()),
            Self::Invalid => return Err(error("Cognito account timestamp is invalid.")),
            Self::Millis(n) => *n,
        };
        let date = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
            .map_err(|_| error("Cognito account timestamp is invalid."))?;
        let year = date.year();
        let year = if (0..=9999).contains(&year) {
            format!("{year:04}")
        } else {
            format!(
                "{}{abs:06}",
                if year < 0 { '-' } else { '+' },
                abs = year.unsigned_abs()
            )
        };
        Ok(format!(
            "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            date.month() as u8,
            date.day(),
            date.hour(),
            date.minute(),
            date.second(),
            date.millisecond()
        ))
    }
}
fn primitive_string(v: &Value) -> std::result::Result<String, native::Failure> {
    Ok(match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => ryu_js::Buffer::new()
            .format(n.as_f64().unwrap_or(f64::NAN))
            .into(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|v| {
                if v.is_null() {
                    Ok(String::new())
                } else {
                    primitive_string(v)
                }
            })
            .collect::<std::result::Result<Vec<_>, _>>()?
            .join(","),
        Value::Object(m) => {
            if m.contains_key("toString") {
                return Err(native::Failure::Unavailable);
            }
            "[object Object]".into()
        }
    })
}
fn number(v: Option<&Value>) -> std::result::Result<f64, native::Failure> {
    let Some(v) = v else {
        return Ok(f64::NAN);
    };
    Ok(match v {
        Value::Null => 0.,
        Value::Bool(b) => {
            if *b {
                1.
            } else {
                0.
            }
        }
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        _ => {
            let s = primitive_string(v)?;
            let s = s.trim_matches(js_space);
            if s.is_empty() {
                0.
            } else if let Some((radix, digits)) =
                [(16, ["0x", "0X"]), (2, ["0b", "0B"]), (8, ["0o", "0O"])]
                    .into_iter()
                    .find_map(|(radix, prefixes)| {
                        prefixes
                            .into_iter()
                            .find_map(|p| s.strip_prefix(p))
                            .map(|digits| (radix, digits))
                    })
            {
                u128::from_str_radix(digits, radix)
                    .map(|n| n as f64)
                    .unwrap_or(f64::NAN)
            } else {
                s.parse().unwrap_or(f64::NAN)
            }
        }
    })
}
pub mod passwords;
