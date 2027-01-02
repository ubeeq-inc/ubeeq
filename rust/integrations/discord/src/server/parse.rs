use super::*;

pub(super) fn echoes(v: &Value, token: &str) -> bool {
    match v {
        Value::String(s) => s.contains(token),
        Value::Number(n) if token.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
            n.to_string().contains(token)
        }
        Value::Array(items) => items.iter().any(|v| echoes(v, token)),
        Value::Object(row) => row.values().any(|v| echoes(v, token)),
        _ => false,
    }
}
pub(super) fn target(id: &str) -> Result<(), Error> {
    if !snowflake(id) {
        return Err(Error::WrongDestination);
    }
    Ok(())
}
pub(super) fn id(row: &Value) -> Result<&str, Error> {
    row["id"]
        .as_str()
        .filter(|s| snowflake(s))
        .ok_or(Error::InvalidResponse)
}
pub(super) fn name(v: &Value, secret: &str) -> Result<String, Error> {
    v.as_str()
        .filter(|s| label(s, secret))
        .map(String::from)
        .ok_or(Error::InvalidResponse)
}
fn image(v: &Value, secret: &str) -> Result<Option<String>, Error> {
    if v.is_null() {
        return Ok(None);
    }
    let value = v
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s.contains(secret)
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
        .ok_or(Error::InvalidResponse)?;
    Ok(Some(value.into()))
}
pub(super) fn identity(me: &Value, app: &Value, secret: &str) -> Result<BotIdentity, Error> {
    if me["bot"] != true {
        return Err(Error::InvalidCredential);
    }
    let uid = id(me)?;
    let application = id(app)?;
    if let Some(bot) = app.get("bot")
        && (id(bot)? != uid || bot.get("bot").is_some_and(|v| v != true))
    {
        return Err(Error::WrongDestination);
    }
    if uid.contains(secret) || application.contains(secret) {
        return Err(Error::InvalidResponse);
    }
    Ok(BotIdentity {
        application_id: application.into(),
        bot_user_id: uid.into(),
        username: name(&me["username"], secret)?,
        avatar_url: image(&me["avatar"], secret)?
            .map(|hash| format!("https://cdn.discordapp.com/avatars/{uid}/{hash}.png")),
    })
}
pub(super) fn guild(row: &Value, secret: &str) -> Result<Guild, Error> {
    let id = id(row)?;
    if id.contains(secret) {
        return Err(Error::InvalidResponse);
    }
    Ok(Guild {
        id: id.into(),
        name: name(&row["name"], secret)?,
        icon: image(&row["icon"], secret)?,
    })
}
pub(super) fn page(body: &Value, after: Option<&str>, secret: &str) -> Result<Vec<Guild>, Error> {
    let rows = body
        .as_array()
        .filter(|v| v.len() <= PAGE)
        .ok_or(Error::InvalidResponse)?;
    let mut seen = BTreeSet::new();
    rows.iter()
        .map(|v| {
            let value = guild(v, secret)?;
            if Some(value.id.as_str()) == after || !seen.insert(value.id.clone()) {
                return Err(Error::InvalidResponse);
            }
            Ok(value)
        })
        .collect()
}
pub(super) fn bits(v: &Value) -> Result<u128, Error> {
    v.as_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .ok_or(Error::InvalidResponse)
}
