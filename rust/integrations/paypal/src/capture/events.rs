//! Read-only reconciliation from provider IDs in a verified event.
use super::*;
use time::{
    Duration, OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description,
};

fn id(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| identifier(s, 200))
        .ok_or(Error::Identity)
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or(Error::Identity)
}
fn refund_capture(row: &Value) -> Result<&str> {
    let up = row["links"]
        .as_array()
        .and_then(|links| links.iter().find(|l| l["rel"] == "up"))
        .ok_or(Error::Identity)?;
    let href = text(&up["href"])?;
    // Extract an identifier only. The supplied URL is never requested.
    [
        "api.paypal.com",
        "api-m.paypal.com",
        "api.sandbox.paypal.com",
        "api-m.sandbox.paypal.com",
    ]
    .iter()
    .find_map(|host| href.strip_prefix(&format!("https://{host}/v2/payments/captures/")))
    .filter(|s| identifier(s, 200))
    .ok_or(Error::Identity)
}

struct Reader<'a> {
    origin: &'a str,
    merchant: &'a str,
    client: Client,
    token: String,
}
impl Reader<'_> {
    async fn get(&self, prefix: &str, expected: &str) -> Result<Value> {
        if !identifier(expected, 200) {
            return Err(Error::Identity);
        }
        let row = json_body(
            self.client
                .get(format!("{}{prefix}/{expected}", self.origin))
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|_| Error::Unknown)?,
        )
        .await?;
        let field = if prefix == "/v1/customer/disputes" {
            "dispute_id"
        } else {
            "id"
        };
        if row[field] != expected {
            return Err(Error::Identity);
        }
        Ok(row)
    }
    async fn detail(&self, capture_id: &str) -> Result<Value> {
        let capture = self.get("/v2/payments/captures", capture_id).await?;
        let order = self
            .get(
                "/v2/checkout/orders",
                id(&capture["supplementary_data"]["related_ids"]["order_id"])?,
            )
            .await?;
        let units = order["purchase_units"].as_array().ok_or(Error::Identity)?;
        if units.len() != 1
            || text(&units[0]["payee"]["merchant_id"]).is_err()
            || (!self.merchant.is_empty() && units[0]["payee"]["merchant_id"] != self.merchant)
        {
            return Err(Error::Identity);
        }
        let rows = units[0]["payments"]["captures"]
            .as_array()
            .ok_or(Error::Identity)?;
        if !rows.iter().any(|c| c["id"] == capture_id) {
            return Err(Error::Identity);
        }
        evidence(&order, &capture, capture_id, rows.len() > 1)
    }
    async fn read(&self, kind: &str, resource: &Value, now: OffsetDateTime) -> Result<Vec<Value>> {
        if kind.starts_with("BILLING.SUBSCRIPTION.") || kind.starts_with("PAYMENT.SALE.") {
            let field = if kind.starts_with("PAYMENT.SALE.") {
                "billing_agreement_id"
            } else {
                "id"
            };
            if self.merchant.is_empty() {
                return Err(Error::Identity);
            }
            let sub = self
                .get("/v1/billing/subscriptions", id(&resource[field])?)
                .await?;
            return self.transactions(&sub, now).await;
        }
        if kind.starts_with("CUSTOMER.DISPUTE.") {
            let dispute = self
                .get("/v1/customer/disputes", id(&resource["dispute_id"])?)
                .await?;
            let mut result = vec![];
            let mut seen = HashSet::new();
            for row in dispute["disputed_transactions"]
                .as_array()
                .ok_or(Error::Identity)?
            {
                if row["seller_transaction_id"].is_null() {
                    continue;
                }
                let key = id(&row["seller_transaction_id"])?;
                if !seen.insert(key) {
                    continue;
                }
                let mut detail = self.detail(key).await?;
                detail["dispute"] = json!(text(&dispute["status"])?);
                result.push(detail);
            }
            if result.is_empty() {
                return Err(Error::Identity);
            }
            return Ok(result);
        }
        if kind.starts_with("PAYMENT.REFUND.") || kind == "PAYMENT.CAPTURE.REFUNDED" {
            let refund = self
                .get("/v2/payments/refunds", id(&resource["id"])?)
                .await?;
            let mut row = self.detail(refund_capture(&refund)?).await?;
            if refund["amount"]["currency_code"] != row["currency"] {
                return Err(Error::Identity);
            }
            let amount = minor(&refund["amount"]["value"], text(&row["currency"])?)?;
            row["refunds"] =
                json!([{"id":refund["id"],"state":text(&refund["status"])?,"amountMinor":amount}]);
            return Ok(vec![row]);
        }
        if kind.starts_with("PAYMENT.CAPTURE.") {
            let mut row = self.detail(id(&resource["id"])?).await?;
            if kind == "PAYMENT.CAPTURE.REVERSED" {
                row["status"] = json!("reversed");
                row["refundedMinor"] = json!(0);
            }
            return Ok(vec![row]);
        }
        Err(Error::Identity)
    }
    async fn transactions(&self, sub: &Value, now: OffsetDateTime) -> Result<Vec<Value>> {
        let subscription = id(&sub["id"])?;
        let reference = text(&sub["custom_id"])?;
        if (!sub["plan_overridden"].is_null() && sub["plan_overridden"] != false)
            || (!sub["quantity"].is_null() && sub["quantity"] != "1")
        {
            return Err(Error::Identity);
        }
        let plan_id = id(&sub["plan_id"])?;
        let plan = self.get("/v1/billing/plans", plan_id).await?;
        let interval = interval(&plan)?;
        let created = OffsetDateTime::parse(text(&sub["create_time"])?, &Rfc3339)
            .map_err(|_| Error::Identity)?;
        let mut start = created.max(now - Duration::days(400));
        let mut result = vec![];
        let mut seen = std::collections::HashMap::new();
        while start < now {
            let end = now.min(start + Duration::days(179));
            let url = format!(
                "{}/v1/billing/subscriptions/{subscription}/transactions",
                self.origin
            );
            let response = self
                .client
                .get(url)
                .query(&[("start_time", stamp(start)?), ("end_time", stamp(end)?)])
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|_| Error::Unknown)?;
            let page = json_body(response).await?;
            if !page["total_pages"].is_null()
                && !matches!(page["total_pages"].as_u64(), Some(0 | 1))
            {
                return Err(Error::Unknown);
            }
            for sale in page["transactions"].as_array().ok_or(Error::Unknown)? {
                let status = match sale["status"].as_str() {
                    Some("COMPLETED") => "completed",
                    Some("PARTIALLY_REFUNDED") => "partially_refunded",
                    Some("REFUNDED") => "refunded",
                    Some("REVERSED") => "reversed",
                    _ => continue,
                };
                let key = id(&sale["id"])?;
                if let Some(previous) = seen.insert(key.to_owned(), sale.clone()) {
                    if previous != *sale {
                        return Err(Error::Identity);
                    }
                    continue;
                }
                let gross = &sale["amount_with_breakdown"]["gross_amount"];
                let currency = text(&gross["currency_code"])?;
                let paid = minor(&gross["value"], currency)?;
                let at = text(&sale["time"])?;
                result.push(json!({"captureId":key,"orderId":subscription,"reference":reference,"merchantId":self.merchant,
                    "currency":currency,"paidMinor":paid,"refundedMinor":if status=="refunded"{paid}else{0},"status":status,
                    "updatedAt":at,"paidAt":at,"subscriptionInterval":interval,"subscriptionPlanId":plan_id}));
            }
            start = end;
        }
        Ok(result)
    }
}
fn stamp(at: OffsetDateTime) -> Result<String> {
    at.to_offset(time::UtcOffset::UTC)
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .map_err(|_| Error::Identity)
}
pub(super) fn interval(plan: &Value) -> Result<&'static str> {
    let cycles = plan["billing_cycles"].as_array().ok_or(Error::Identity)?;
    let [cycle] = cycles.as_slice() else {
        return Err(Error::Identity);
    };
    let zero = |n: &Value| {
        n.is_null()
            || n.as_f64() == Some(0.)
            || n.as_str().is_some_and(|s| s.parse::<f64>() == Ok(0.))
    };
    if cycle["tenure_type"] != "REGULAR"
        || cycle["frequency"]["interval_count"] != 1
        || cycle["total_cycles"] != 0
        || !cycle["pricing_scheme"]["fixed_price"].is_object()
        || !zero(&plan["taxes"]["percentage"])
        || !zero(&plan["payment_preferences"]["setup_fee"]["value"])
    {
        return Err(Error::Identity);
    }
    match cycle["frequency"]["interval_unit"].as_str() {
        Some("MONTH") => Ok("month"),
        Some("YEAR") => Ok("year"),
        _ => Err(Error::Identity),
    }
}

/// The caller must already have verified the event and selected the stored
/// credentials for its exact connection. No payment mutations are sent.
pub async fn reconcile(
    environment: &str,
    client_id: &str,
    secret: &str,
    merchant: &str,
    kind: &str,
    resource: &Value,
    now: OffsetDateTime,
) -> Result<Vec<Value>> {
    let origin = api_origin(environment)?;
    if merchant.is_empty()
        && (kind.starts_with("BILLING.SUBSCRIPTION.") || kind.starts_with("PAYMENT.SALE."))
    {
        return Err(Error::Identity);
    }
    let (client, token) = authenticate(origin, client_id, secret).await?;
    Reader {
        origin,
        client,
        merchant,
        token,
    }
    .read(kind, resource, now)
    .await
}

/// A lookup from a persisted checkout or payment, never a supplied URL.
pub enum Lookup<'a> {
    Capture(&'a str),
    Order(&'a str),
    Subscription {
        subscription: &'a str,
        reference: Option<&'a str>,
        plan: Option<&'a str>,
    },
}
impl<'a> Lookup<'a> {
    /// Choose a provider read from a previously authorized Commerce payment.
    /// A subscription sale references the checkout, while an independent
    /// capture always uses its own payment identity.
    pub fn payment(source: &'a Value) -> Result<Self> {
        let order = id(&source["providerOrderId"])?;
        if order.starts_with("I-") && source["checkoutId"].is_string() {
            text(&source["checkoutId"])?;
            Ok(Self::Subscription {
                subscription: order,
                reference: None,
                plan: None,
            })
        } else {
            Ok(Self::Capture(id(&source["providerPaymentId"])?))
        }
    }

    /// A pending subscription must match both the reference and the saved
    /// plan. A one-time checkout is observed through its order instead.
    pub fn checkout(source: &'a Value) -> Result<Self> {
        let order = id(&source["providerOrderId"])?;
        if source["billing"].is_null() {
            Ok(Self::Order(order))
        } else {
            Ok(Self::Subscription {
                subscription: order,
                reference: Some(text(&source["reference"])?),
                plan: Some(id(&source["providerPlanId"])?),
            })
        }
    }
}

pub async fn recheck(
    environment: &str,
    client_id: &str,
    secret: &str,
    merchant: &str,
    lookup: Lookup<'_>,
    now: OffsetDateTime,
) -> Result<(Vec<Value>, Option<String>)> {
    if merchant.is_empty() {
        return Err(Error::Identity);
    }
    let origin = api_origin(environment)?;
    let (client, token) = authenticate(origin, client_id, secret).await?;
    Reader {
        origin,
        merchant,
        client,
        token,
    }
    .lookup(lookup, now)
    .await
}
impl Reader<'_> {
    async fn lookup(
        &self,
        lookup: Lookup<'_>,
        now: OffsetDateTime,
    ) -> Result<(Vec<Value>, Option<String>)> {
        match lookup {
            Lookup::Capture(key) => Ok((vec![self.detail(key).await?], None)),
            Lookup::Order(key) => {
                let order = self.get("/v2/checkout/orders", key).await?;
                let units = order["purchase_units"].as_array().ok_or(Error::Identity)?;
                if units.len() != 1 || units[0]["payee"]["merchant_id"] != self.merchant {
                    return Err(Error::Identity);
                }
                let captures = match &units[0]["payments"]["captures"] {
                    Value::Null => &[][..],
                    Value::Array(rows) => rows.as_slice(),
                    _ => return Err(Error::Identity),
                };
                let mut result = vec![];
                let mut seen = HashSet::new();
                for row in captures {
                    let capture_id = id(&row["id"])?;
                    if !seen.insert(capture_id) {
                        return Err(Error::Identity);
                    }
                    let capture = self.get("/v2/payments/captures", capture_id).await?;
                    result.push(evidence(&order, &capture, capture_id, captures.len() > 1)?);
                }
                Ok((result, Some(text(&order["status"])?.to_owned())))
            }
            Lookup::Subscription {
                subscription,
                reference,
                plan,
            } => {
                let sub = self.get("/v1/billing/subscriptions", subscription).await?;
                if reference.is_some_and(|r| sub["custom_id"] != r)
                    || plan.is_some_and(|p| sub["plan_id"] != p)
                {
                    return Err(Error::Identity);
                }
                Ok((
                    self.transactions(&sub, now).await?,
                    Some(text(&sub["status"])?.to_owned()),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_sources_choose_distinct_read_targets() {
        let mut row =
            json!({"providerOrderId":"order","providerPaymentId":"capture","checkoutId":"local"});
        assert!(matches!(Lookup::checkout(&row), Ok(Lookup::Order("order"))));
        assert!(matches!(
            Lookup::payment(&row),
            Ok(Lookup::Capture("capture"))
        ));
        row["providerOrderId"] = json!("I-order");
        assert!(matches!(
            Lookup::payment(&row),
            Ok(Lookup::Subscription {
                subscription: "I-order",
                reference: None,
                plan: None
            })
        ));
        row["checkoutId"] = Value::Null;
        assert!(matches!(
            Lookup::payment(&row),
            Ok(Lookup::Capture("capture"))
        ));
        row["billing"] = json!({});
        assert!(Lookup::checkout(&row).is_err());
        row["reference"] = json!("ref");
        assert!(Lookup::checkout(&row).is_err());
        row["providerPlanId"] = json!("P-plan");
        assert!(matches!(
            Lookup::checkout(&row),
            Ok(Lookup::Subscription {
                subscription: "I-order",
                reference: Some("ref"),
                plan: Some("P-plan")
            })
        ));
        row["providerOrderId"] = json!("other/path");
        assert!(Lookup::checkout(&row).is_err());
        assert!(Lookup::payment(&row).is_err());
    }

    #[tokio::test]
    async fn provider_requests_and_evidence_match_node() {
        let process = std::process::Command::new("node")
            .arg("tests/events.mjs")
            .output()
            .unwrap();
        assert!(
            process.status.success(),
            "{}",
            String::from_utf8_lossy(&process.stderr)
        );
        for case in serde_json::from_slice::<Vec<Value>>(&process.stdout).unwrap() {
            let steps = serde_json::from_value(case["steps"].clone()).unwrap();
            let (origin, task) = super::super::tests::server(steps);
            let (client, token) = authenticate(&origin, "app", "fixture").await.unwrap();
            let reader = Reader {
                client,
                token,
                origin: &origin,
                merchant: "M",
            };
            let now = OffsetDateTime::parse(case["now"].as_str().unwrap(), &Rfc3339).unwrap();
            let rows = reader
                .read(case["kind"].as_str().unwrap(), &case["resource"], now)
                .await;
            task.join().unwrap();
            assert_eq!(json!(rows.unwrap()), case["expected"]);
        }
    }
    #[tokio::test]
    async fn pending_order_requires_the_intended_seller() {
        for merchant in ["M", "other"] {
            let (origin, task) = super::super::tests::server(vec![(
                "GET /v2/checkout/orders/O ".into(),
                200,
                json!({"id":"O","status":"APPROVED","purchase_units":[{"payee":{"merchant_id":merchant}}]}),
            )]);
            let (client, token) = authenticate(&origin, "app", "fixture").await.unwrap();
            let reader = Reader {
                client,
                token,
                origin: &origin,
                merchant: "M",
            };
            let result = reader
                .lookup(Lookup::Order("O"), OffsetDateTime::now_utc())
                .await;
            task.join().unwrap();
            if merchant == "M" {
                assert_eq!(result.unwrap(), (vec![], Some("APPROVED".into())))
            } else {
                assert!(matches!(result, Err(Error::Identity)))
            }
        }
    }
    #[test]
    fn refund_relations_and_plan_terms_are_bounded() {
        for href in [
            "http://api.paypal.com/v2/payments/captures/C",
            "https://api.paypal.com.evil.test/v2/payments/captures/C",
            "https://api.paypal.com/v2/payments/captures/C?query",
            "https://api.paypal.com/v2/payments/captures/../C",
        ] {
            assert_eq!(
                refund_capture(&json!({"links":[{"rel":"up","href":href}]})),
                Err(Error::Identity)
            );
        }
        let mut plan = json!({"billing_cycles":[{"frequency":{"interval_unit":"YEAR","interval_count":1},"total_cycles":0,"tenure_type":"REGULAR","pricing_scheme":{"fixed_price":{"value":"1.00"}}}]});
        assert_eq!(interval(&plan), Ok("year"));
        plan["taxes"] = json!({"percentage":"1"});
        assert_eq!(interval(&plan), Err(Error::Identity));
    }
}
