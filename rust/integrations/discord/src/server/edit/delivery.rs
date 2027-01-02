use super::*;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Method, StatusCode};

/// Transport and verification failures after dispatch cannot prove the
/// absence of a change. The caller retains its evidence for reconciliation.
#[derive(Debug, PartialEq, Eq)]
pub enum DeliveryError {
    Rejected,
    InvalidCredential,
    Denied,
    NotFound,
    RateLimited { retry_after_seconds: Option<u64> },
    Unconfirmed { channel_id: Option<String> },
}

fn delay(text: &str) -> Option<u64> {
    let seconds = text.trim().parse::<f64>().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| seconds.ceil() as u64)
}
fn payload(rows: &[Overwrite]) -> Value {
    Value::Array(
        rows.iter()
            .map(|r| {
                json!({"id":r.id,"type":u8::from(r.member),
        "allow":r.allow.to_string(),"deny":r.deny.to_string()})
            })
            .collect(),
    )
}

impl Prepared<'_> {
    fn request(&self) -> Result<reqwest::RequestBuilder, DeliveryError> {
        let mut body = json!({});
        if let Some(name) = &self.name {
            body["name"] = json!(name);
        }
        if let Some(rows) = &self.overwrites {
            body["permission_overwrites"] = payload(rows);
        }
        let (method, path, audit) = match &self.target {
            Target::Create { topic } => {
                body["type"] = json!(self.kind);
                if let Some(topic) = topic {
                    body["topic"] = json!(topic);
                }
                (
                    Method::POST,
                    format!("/guilds/{}/channels", self.guild),
                    "Create%20channel",
                )
            }
            Target::Edit { channel, .. } => (
                Method::PATCH,
                format!("/channels/{channel}"),
                "Edit%20channel",
            ),
            Target::Remove { channel } => (
                Method::DELETE,
                format!("/channels/{channel}"),
                "Delete%20channel",
            ),
        };
        let mut request = self
            .transport
            .client
            .request(method, format!("{}{path}", self.transport.base))
            .header(AUTHORIZATION, self.transport.auth.clone())
            .header("x-audit-log-reason", audit);
        if !matches!(self.target, Target::Remove { .. }) {
            if parse::echoes(&body, self.transport.token) {
                return Err(DeliveryError::Rejected);
            }
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        Ok(request)
    }
    fn verify(&self, body: Value) -> Result<Channel, DeliveryError> {
        use DeliveryError::Unconfirmed;
        let unknown = || Unconfirmed { channel_id: None };
        if parse::echoes(&body, self.transport.token) {
            return Err(unknown());
        }
        let observed = parse::id(&body).map_err(|_| unknown())?;
        let expected = match &self.target {
            Target::Create { .. } => observed,
            Target::Edit { channel, .. } | Target::Remove { channel } => channel,
        };
        if observed != expected || body["guild_id"] != self.guild || body["type"] != self.kind {
            return Err(unknown());
        }
        let mismatch = || Unconfirmed {
            channel_id: Some(observed.into()),
        };
        let channel = Channel::read(&body, &self.guild, observed, self.transport.token)
            .map_err(|_| mismatch())?;
        if self
            .name
            .as_ref()
            .is_some_and(|v| *v != channel.channel.name)
            || self.overwrites.as_ref().is_some_and(|v| {
                !channel.overwrites_observed || !access::same(v, &channel.overwrites)
            })
            || matches!(&self.target,Target::Create{topic:Some(topic)} if body["topic"]!=*topic)
        {
            return Err(mismatch());
        }
        if let Target::Edit {
            previous_name,
            previous_overwrites,
            ..
        } = &self.target
            && ((self.name.is_none() && previous_name != &channel.channel.name)
                || (self.overwrites.is_none()
                    && (!channel.overwrites_observed
                        || !access::same(previous_overwrites, &channel.overwrites))))
        {
            return Err(mismatch());
        }
        Ok(channel)
    }

    /// Consume one prepared change. The host records a fenced dispatch
    /// before calling and must reconcile any lost or unconfirmed reply.
    pub async fn execute(self) -> Result<Channel, DeliveryError> {
        use DeliveryError::*;
        let unknown = || Unconfirmed { channel_id: None };
        let response = self.request()?.send().await.map_err(|_| unknown())?;
        match response.status() {
            StatusCode::BAD_REQUEST => return Err(Rejected),
            StatusCode::FORBIDDEN => return Err(Denied),
            StatusCode::UNAUTHORIZED => return Err(InvalidCredential),
            StatusCode::NOT_FOUND => return Err(NotFound),
            StatusCode::TOO_MANY_REQUESTS => {
                let header = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(delay);
                let body = Inspector::response_json(response, 16 * 1024)
                    .await
                    .ok()
                    .and_then(|v| {
                        let value = &v["retry_after"];
                        if let Some(s) = value.as_str() {
                            delay(s)
                        } else if value.is_number() {
                            delay(&value.to_string())
                        } else {
                            None
                        }
                    });
                return Err(RateLimited {
                    retry_after_seconds: header.max(body),
                });
            }
            StatusCode::OK | StatusCode::CREATED => {}
            _ => return Err(unknown()),
        }
        let body = Inspector::response_json(response, OBJECT)
            .await
            .map_err(|_| unknown())?;
        self.verify(body)
    }
}
