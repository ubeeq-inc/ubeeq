//! One-time checkout capture. Never infer fulfillment from approval or from
//! the POST response. Re-read the order and every referenced capture.
use super::*;
use std::collections::HashSet;

pub struct Checkout<'a> {
    pub environment: &'a str,
    pub order_id: &'a str,
    pub merchant_id: &'a str,
    pub reference: &'a str,
    pub currency: &'a str,
    pub amount_minor: u64,
    pub request_id: &'a str,
}

pub enum Observation<'a> {
    Approved(Approval<'a>),
    NotApproved,
    Evidence(Vec<Value>),
}
pub struct Approval<'a> {
    client: Client,
    origin: &'a str,
    token: String,
    checkout: Checkout<'a>,
}

fn minor(value: &Value, currency: &str) -> Result<u64> {
    let digits = match currency {
        "JPY" | "HUF" | "TWD" => 0,
        "AUD" | "BRL" | "CAD" | "CHF" | "CNY" | "CZK" | "DKK" | "EUR" | "GBP" | "HKD" | "ILS"
        | "MXN" | "MYR" | "NOK" | "NZD" | "PHP" | "PLN" | "SEK" | "SGD" | "THB" | "USD" => 2,
        _ => return Err(Error::Identity),
    };
    let text = value.as_str().ok_or(Error::Identity)?;
    let (whole, fraction) = match text.split_once('.') {
        Some((_, "")) => return Err(Error::Identity),
        Some(parts) => parts,
        None => (text, ""),
    };
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || fraction.bytes().skip(digits).any(|b| b != b'0')
    {
        return Err(Error::Identity);
    }
    let mut result = 0u64;
    for b in whole
        .bytes()
        .chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(digits))
    {
        result = result * 10 + u64::from(b - b'0');
        if result > 9_007_199_254_740_991 {
            return Err(Error::Identity);
        }
    }
    Ok(result)
}

fn unit(order: &Value, expected: &Checkout<'_>) -> Result<()> {
    let units = order["purchase_units"].as_array().ok_or(Error::Identity)?;
    if order["id"] != expected.order_id || units.len() != 1 {
        return Err(Error::Identity);
    }
    let unit = &units[0];
    if unit["custom_id"] != expected.reference
        || unit["payee"]["merchant_id"] != expected.merchant_id
        || unit["amount"]["currency_code"] != expected.currency
        || minor(&unit["amount"]["value"], expected.currency)? != expected.amount_minor
    {
        return Err(Error::Identity);
    }
    Ok(())
}
fn configuration(unit: &Value, currency: &str) -> Result<bool> {
    if !unit["items"].is_null()
        && unit["items"]
            .as_array()
            .ok_or(Error::Identity)?
            .iter()
            .any(|i| i["quantity"] != "1")
    {
        return Ok(false);
    }
    let parts = &unit["amount"]["breakdown"];
    if !parts.is_null() && !parts.is_object() {
        return Err(Error::Identity);
    }
    for name in [
        "tax_total",
        "shipping",
        "handling",
        "insurance",
        "shipping_discount",
        "discount",
    ] {
        if !parts[name].is_null() && minor(&parts[name]["value"], currency)? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

fn evidence(
    order: &Value,
    capture: &Value,
    id: &str,
    expected: &Checkout<'_>,
    multiple: bool,
) -> Result<Value> {
    let unit = &order["purchase_units"][0];
    let related = &capture["supplementary_data"]["related_ids"]["order_id"];
    if capture["id"] != id
        || capture["amount"]["currency_code"] != expected.currency
        || (!related.is_null() && related != expected.order_id)
    {
        return Err(Error::Identity);
    }
    let paid = minor(&capture["amount"]["value"], expected.currency)?;
    if paid == 0 {
        return Err(Error::Identity);
    }
    let status = match capture["status"].as_str() {
        Some("COMPLETED") => "completed",
        Some("PENDING") => "pending",
        Some("DECLINED" | "FAILED") => "failed",
        Some("PARTIALLY_REFUNDED") => "partially_refunded",
        Some("REFUNDED") => "refunded",
        _ => return Err(Error::Unknown),
    };
    let updated = capture["update_time"]
        .as_str()
        .or_else(|| capture["create_time"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or(Error::Identity)?;
    let mut output = json!({"captureId":id,"orderId":expected.order_id,"reference":expected.reference,
        "merchantId":expected.merchant_id,"currency":expected.currency,"paidMinor":paid,
        "refundedMinor":if status=="refunded"{paid}else{0},"status":status,"updatedAt":updated,
        "unsupported":multiple||paid!=expected.amount_minor||!configuration(unit,expected.currency)?});
    if let Some(email) = order["payer"]["email_address"]
        .as_str()
        .or_else(|| order["payment_source"]["paypal"]["email_address"].as_str())
    {
        output["buyerEmail"] = json!(email);
    }
    if let Some(items) = unit["items"].as_array().filter(|v| v.len() == 1) {
        if let Some(sku) = items[0]["sku"].as_str() {
            output["mappingId"] = json!(sku);
        }
    }
    Ok(output)
}

impl<'a> Checkout<'a> {
    pub async fn observe(self, client_id: &str, secret: &str) -> Result<Observation<'a>> {
        let origin = api_origin(self.environment)?;
        self.read(origin, client_id, secret).await
    }
    async fn read(self, origin: &'a str, client_id: &str, secret: &str) -> Result<Observation<'a>> {
        if !identifier(self.order_id, 200)
            || !identifier(self.request_id, 108)
            || self.reference.is_empty()
            || self.merchant_id.is_empty()
            || self.amount_minor == 0
        {
            return Err(Error::Identity);
        }
        let (client, token) = authenticate(origin, client_id, secret).await?;
        let session = Approval {
            client,
            origin,
            token,
            checkout: self,
        };
        let order = session.order().await?;
        if let Some(rows) = session.reconcile(&order).await? {
            return Ok(Observation::Evidence(rows));
        }
        match order["status"].as_str() {
            Some("APPROVED")
                if configuration(&order["purchase_units"][0], session.checkout.currency)? =>
            {
                Ok(Observation::Approved(session))
            }
            Some("COMPLETED") => Err(Error::Unknown),
            _ => Ok(Observation::NotApproved),
        }
    }
}
impl Approval<'_> {
    async fn get(&self, path: &str) -> Result<Value> {
        json_body(
            self.client
                .get(format!("{}{path}", self.origin))
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|_| Error::Unknown)?,
        )
        .await
    }
    async fn order(&self) -> Result<Value> {
        let order = self
            .get(&format!("/v2/checkout/orders/{}", self.checkout.order_id))
            .await?;
        unit(&order, &self.checkout)?;
        Ok(order)
    }
    async fn reconcile(&self, order: &Value) -> Result<Option<Vec<Value>>> {
        let payments = &order["purchase_units"][0]["payments"];
        if !payments.is_null() && !payments.is_object() {
            return Err(Error::Identity);
        }
        let captures = &payments["captures"];
        if captures.is_null() {
            return Ok(None);
        }
        let rows = captures.as_array().ok_or(Error::Identity)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let mut seen = HashSet::new();
        let mut result = vec![];
        for row in rows {
            let id = row["id"]
                .as_str()
                .filter(|id| identifier(id, 200))
                .ok_or(Error::Identity)?;
            if !seen.insert(id) {
                return Err(Error::Identity);
            }
            let detail = self.get(&format!("/v2/payments/captures/{id}")).await?;
            result.push(evidence(
                order,
                &detail,
                id,
                &self.checkout,
                rows.len() > 1,
            )?);
        }
        Ok(Some(result))
    }
    /// Consume a verified approval only after the worker persists its intent.
    /// If the result is uncertain, reconcile with observe without another POST.
    pub async fn capture(self) -> Result<Vec<Value>> {
        let response = self
            .client
            .post(format!(
                "{}/v2/checkout/orders/{}/capture",
                self.origin, self.checkout.order_id
            ))
            .bearer_auth(&self.token)
            .header("PayPal-Request-Id", self.checkout.request_id)
            .header("Prefer", "return=representation")
            .json(&json!({}))
            .send()
            .await;
        let refused = response
            .as_ref()
            .is_ok_and(|r| matches!(r.status().as_u16(), 400 | 401 | 403 | 404 | 422));
        drop(response);
        let order = self.order().await.map_err(|_| Error::Unknown)?;
        self.reconcile(&order)
            .await
            .map_err(|_| Error::Unknown)?
            .ok_or(if refused {
                Error::Rejected
            } else {
                Error::Unknown
            })
    }
}

#[cfg(test)]
mod tests;
