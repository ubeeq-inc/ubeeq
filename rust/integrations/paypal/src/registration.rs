//! Exact callback ownership and recovery for managed PayPal webhooks.
use super::{api_origin, identifier};
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Value, json};
const EVENTS: &[&str] = &[
    "PAYMENT.CAPTURE.COMPLETED",
    "PAYMENT.CAPTURE.PENDING",
    "PAYMENT.CAPTURE.DECLINED",
    "PAYMENT.CAPTURE.REFUNDED",
    "PAYMENT.CAPTURE.REVERSED",
    "CHECKOUT.ORDER.APPROVED",
    "CHECKOUT.PAYMENT-APPROVAL.REVERSED",
    "PAYMENT.REFUND.PENDING",
    "PAYMENT.REFUND.FAILED",
    "BILLING.SUBSCRIPTION.CREATED",
    "BILLING.SUBSCRIPTION.ACTIVATED",
    "BILLING.SUBSCRIPTION.UPDATED",
    "BILLING.SUBSCRIPTION.EXPIRED",
    "BILLING.SUBSCRIPTION.CANCELLED",
    "BILLING.SUBSCRIPTION.SUSPENDED",
    "BILLING.SUBSCRIPTION.PAYMENT.FAILED",
    "PAYMENT.SALE.COMPLETED",
    "PAYMENT.SALE.REFUNDED",
    "PAYMENT.SALE.REVERSED",
    "CUSTOMER.DISPUTE.CREATED",
    "CUSTOMER.DISPUTE.UPDATED",
    "CUSTOMER.DISPUTE.RESOLVED",
];
const INVALID: &str = "provider_invalid_response";
const UNKNOWN: &str = "provider_outcome_unknown";
type Reply<T> = Result<T, &'static str>;
async fn body(mut response: reqwest::Response, limit: usize) -> Reply<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNKNOWN)? {
        if chunk.len() > limit - bytes.len() {
            return Err(INVALID);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}
async fn request(req: RequestBuilder) -> Reply<Value> {
    let response = req.send().await.map_err(|_| UNKNOWN)?;
    let status = response.status();
    if !status.is_success() {
        let data = body(response, 65536).await.unwrap_or_default();
        for item in std::iter::once(&data["name"]).chain(
            data["details"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| &i["issue"]),
        ) {
            let reason = match item.as_str() {
                Some("WEBHOOK_NUMBER_LIMIT_EXCEEDED") => "webhook_limit_reached",
                Some("WEBHOOK_URL_ALREADY_EXISTS") => "webhook_destination_conflict",
                Some("PERMISSION_DENIED") => "missing_permissions",
                Some("AUTHENTICATION_FAILURE") => "invalid_credentials",
                Some("PAYEE_ACCOUNT_RESTRICTED") => "merchant_action_required",
                _ => continue,
            };
            return Err(reason);
        }
        return Err(match status.as_u16() {
            401 => "invalid_credentials",
            403 => "missing_permissions",
            429 => "rate_limited",
            500.. => UNKNOWN,
            _ => "provider_rejected",
        });
    }
    if status.as_u16() == 204 {
        return Ok(Value::Null);
    }
    body(response, 1024 * 1024).await
}
#[derive(Debug, PartialEq)]
pub struct Hook {
    pub id: String,
    pub url: String,
    pub events: Vec<String>,
}
impl Hook {
    fn parse(row: &Value) -> Reply<Self> {
        let id = row["id"].as_str().ok_or(INVALID)?;
        if !identifier(id, 200) {
            return Err("invalid_provider_id");
        }
        let events = row["event_types"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .map(|v| v["name"].as_str().map(str::to_owned).ok_or(INVALID))
            .collect::<Reply<_>>()?;
        Ok(Self {
            id: id.into(),
            url: row["url"].as_str().ok_or(INVALID)?.into(),
            events,
        })
    }
    fn complete(&self) -> bool {
        EVENTS
            .iter()
            .all(|name| self.events.iter().any(|s| s == name))
    }
}
pub struct Registration {
    http: Client,
    base: String,
    token: String,
}
impl Registration {
    pub async fn new(environment: &str, client: &str, secret: &str) -> Reply<Self> {
        Self::open(
            api_origin(environment).map_err(|_| "invalid_environment")?,
            client,
            secret,
        )
        .await
    }
    async fn open(origin: &str, client: &str, secret: &str) -> Reply<Self> {
        if !identifier(client, 512) || secret.is_empty() || secret.encode_utf16().count() > 8192 {
            return Err("invalid_credentials");
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|_| UNKNOWN)?;
        let auth = request(
            http.post(format!("{origin}/v1/oauth2/token"))
                .basic_auth(client, Some(secret))
                .header("content-type", "application/x-www-form-urlencoded")
                .body("grant_type=client_credentials"),
        )
        .await?;
        if !auth["token_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            || !auth["expires_in"].as_f64().is_some_and(|n| n > 0.0)
        {
            return Err(INVALID);
        }
        let token = auth["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or(INVALID)?;
        Ok(Self {
            http,
            base: format!("{origin}/v1/notifications/webhooks"),
            token: token.into(),
        })
    }
    fn api(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
    }
    async fn matching(&self, callback: &str) -> Reply<Vec<Hook>> {
        if callback.is_empty() {
            return Err("invalid_callback_base");
        }
        let data = request(self.api(Method::GET, "")).await?;
        let mut hooks = Vec::new();
        for value in data["webhooks"].as_array().ok_or(INVALID)? {
            let hook = Hook::parse(value)?;
            if hook.url == callback {
                hooks.push(hook)
            }
        }
        Ok(hooks)
    }
    pub async fn ensure(&self, callback: &str, current: impl AsyncFn() -> bool) -> Reply<Hook> {
        let mut hooks = self.matching(callback).await?;
        if hooks.len() > 1 {
            return Err("duplicate_managed_webhooks");
        }
        let events = EVENTS.iter().map(|n| json!({"name":n})).collect::<Vec<_>>();
        let mut hook = match hooks.pop() {
            Some(h) => h,
            None if !current().await => return Err("connection_busy"),
            None => Hook::parse(
                &request(
                    self.api(Method::POST, "")
                        .json(&json!({"url":callback,"event_types":events})),
                )
                .await?,
            )?,
        };
        if hook.url != callback {
            return Err("webhook_registration_mismatch");
        }
        if !hook.complete() {
            if !current().await {
                return Err("connection_busy");
            }
            let patch = json!([{"op":"replace","path":"/event_types","value":events}]);
            let updated = Hook::parse(
                &request(
                    self.api(Method::PATCH, &format!("/{}", hook.id))
                        .json(&patch),
                )
                .await?,
            )?;
            if updated.id != hook.id || updated.url != callback || !updated.complete() {
                return Err("webhook_registration_mismatch");
            }
            hook = updated;
        }
        Ok(hook)
    }
    pub async fn remove(&self, callback: &str, current: impl AsyncFn() -> bool) -> Reply<()> {
        for hook in self.matching(callback).await? {
            if !current().await {
                return Err("connection_busy");
            }
            request(self.api(Method::DELETE, &format!("/{}", hook.id))).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
