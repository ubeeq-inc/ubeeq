//! Create only approval resources. Never capture during checkout creation.
use super::*;
use ring::digest::{SHA256, digest};

fn field(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or(Error::Identity)
}
fn id(v: &Value) -> Result<&str> {
    field(v).and_then(|s| identifier(s, 200).then_some(s).ok_or(Error::Identity))
}
fn request_id(reference: &str, kind: &str) -> String {
    digest(&SHA256, format!("{reference}:{kind}").as_bytes()).as_ref()[..19]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
struct Api<'a> {
    client: Client,
    origin: &'a str,
    token: String,
}
impl Api<'_> {
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        json_body(
            request
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|_| Error::Unknown)?,
        )
        .await
    }
    async fn post(
        &self,
        path: &str,
        request: &str,
        body: Value,
        representation: bool,
    ) -> Result<Value> {
        let mut req = self
            .client
            .post(format!("{}{path}", self.origin))
            .header("PayPal-Request-Id", request)
            .json(&body);
        if representation {
            req = req.header("Prefer", "return=representation")
        }
        self.send(req).await
    }
    async fn get(&self, path: &str, key: &str) -> Result<Value> {
        let row = self
            .send(self.client.get(format!("{}{path}/{key}", self.origin)))
            .await?;
        if row["id"] != key {
            return Err(Error::Identity);
        }
        Ok(row)
    }
    async fn update(&self, hook: &str) -> Result<()> {
        let names = [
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
        let values = names.map(|name| json!({"name":name}));
        let row = self
            .send(
                self.client
                    .patch(format!("{}/v1/notifications/webhooks/{hook}", self.origin))
                    .json(&json!([{"op":"replace","path":"/event_types","value":values}])),
            )
            .await?;
        if row["id"] != hook
            || !row["event_types"].as_array().is_some_and(|events| {
                names
                    .iter()
                    .all(|name| events.iter().any(|e| e["name"] == *name))
            })
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
    async fn create(&self, base: &str, order: &Value, offer: &Value, app: &Value) -> Result<Value> {
        let reference = id(&order["reference"])?;
        let currency = field(&order["currency"])?;
        let paid = order["amountMinor"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
            .ok_or(Error::Identity)?;
        let price = if matches!(currency, "JPY" | "HUF" | "TWD") {
            paid.to_string()
        } else {
            format!("{}.{:02}", paid / 100, paid % 100)
        };
        if minor(&json!(price), currency)? != paid {
            return Err(Error::Identity);
        }
        let amount = json!({"currency_code":currency,"value":price});
        let base = reqwest::Url::parse(base).map_err(|_| Error::Identity)?;
        if base.scheme() != "https"
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Identity);
        }
        let back = format!(
            "{}/commerce/checkout/{}",
            base.as_str().trim_end_matches('/'),
            id(&order["id"])?
        );
        let cancel = format!("{back}?cancelled=1");
        let recurring = !offer["billing"].is_null();
        let mut merchant = if app["merchantId"].is_null() {
            None
        } else {
            Some(id(&app["merchantId"])?.to_owned())
        };
        let request = |kind: &str| request_id(reference, kind);
        let mut output = json!({});
        if recurring {
            if !matches!(offer["billing"].as_str(), Some("month" | "year")) {
                return Err(Error::Identity);
            }
            field(&offer["title"])?;
            if !app["webhookId"].is_null() {
                self.update(id(&app["webhookId"])?).await?
            }
        }
        let mut approval = None;
        if !recurring || merchant.is_none() {
            let path = "/v2/checkout/orders";
            let req = if recurring {
                request("seller")
            } else {
                reference.to_owned()
            };
            let result=self.post(path,&req,json!({"intent":"CAPTURE","purchase_units":[{"reference_id":reference,"custom_id":reference,"amount":amount}],
            "payment_source":{"paypal":{"experience_context":{"return_url":back,"cancel_url":if recurring{&back}else{&cancel},"user_action":"PAY_NOW","shipping_preference":"NO_SHIPPING"}}}}),true).await?;
            let key = id(&result["id"])?;
            let snapshot = self.get(path, key).await?;
            let [unit] = snapshot["purchase_units"]
                .as_array()
                .ok_or(Error::Identity)?
                .as_slice()
            else {
                return Err(Error::Identity);
            };
            let seller = id(&unit["payee"]["merchant_id"])?;
            if unit["custom_id"] != reference
                || unit["amount"]["currency_code"] != currency
                || minor(&unit["amount"]["value"], currency)? != paid
                || merchant.as_deref().is_some_and(|m| m != seller)
                || (!order["merchantId"].is_null() && order["merchantId"] != seller)
            {
                return Err(Error::Identity);
            }
            merchant = Some(seller.to_owned());
            if !recurring {
                approval = Some(result)
            }
        }
        if recurring {
            let name = String::from_utf16_lossy(
                &field(&offer["title"])?
                    .encode_utf16()
                    .take(127)
                    .collect::<Vec<_>>(),
            );
            let product=self.post("/v1/catalogs/products",&request("product"),json!({"name":name,"type":"SERVICE","category":"DIGITAL_MEDIA_BOOKS_MOVIES_MUSIC"}),false).await?;
            let product_id = id(&product["id"])?;
            let plans = "/v1/billing/plans";
            let plan=self.post(plans,&request("plan"),json!({"product_id":product_id,"name":name,"status":"ACTIVE",
          "billing_cycles":[{"frequency":{"interval_unit":if offer["billing"]=="month"{"MONTH"}else{"YEAR"},"interval_count":1},"tenure_type":"REGULAR","sequence":1,"total_cycles":0,"pricing_scheme":{"fixed_price":amount}}],
          "payment_preferences":{"auto_bill_outstanding":false,"payment_failure_threshold":1}}),false).await?;
            let plan_id = id(&plan["id"])?;
            let remote = self.get(plans, plan_id).await?;
            let fixed = &remote["billing_cycles"][0]["pricing_scheme"]["fixed_price"];
            if events::interval(&remote)? != offer["billing"]
                || fixed["currency_code"] != currency
                || minor(&fixed["value"], currency)? != paid
                || (!remote["product_id"].is_null() && remote["product_id"] != product_id)
            {
                return Err(Error::Identity);
            }
            let path = "/v1/billing/subscriptions";
            let result=self.post(path,&request("subscription"),json!({"plan_id":plan_id,"custom_id":reference,"application_context":{"user_action":"SUBSCRIBE_NOW","shipping_preference":"NO_SHIPPING","return_url":back,"cancel_url":cancel}}),true).await?;
            let sub = self.get(path, id(&result["id"])?).await?;
            if sub["custom_id"] != reference
                || sub["plan_id"] != plan_id
                || (!sub["plan_overridden"].is_null() && sub["plan_overridden"] != false)
                || (!sub["quantity"].is_null() && sub["quantity"] != "1")
            {
                return Err(Error::Identity);
            }
            output["planId"] = json!(plan_id);
            approval = Some(result);
        }
        let result = approval.ok_or(Error::Identity)?;
        let link = result["links"]
            .as_array()
            .and_then(|links| {
                links
                    .iter()
                    .find(|v| v["rel"] == "approve" || (!recurring && v["rel"] == "payer-action"))
            })
            .ok_or(Error::Identity)?;
        output["approvalUrl"] = json!(field(&link["href"])?);
        output["orderId"] = result["id"].clone();
        output["merchantId"] = json!(merchant.ok_or(Error::Identity)?);
        Ok(output)
    }
}

/// Use only a leased, persisted checkout and its current connection.
pub async fn create(
    base: &str,
    order: &Value,
    offer: &Value,
    app: &Value,
    secret: &str,
) -> Result<Value> {
    for key in ["deploymentId", "ownerId", "environment"] {
        if field(&order[key])? != app[key] || order[key] != offer[key] {
            return Err(Error::Identity);
        }
    }
    if order["state"] != "creating"
        || !order["providerOrderId"].is_null()
        || app["state"] == "disconnected"
        || field(&order["connectionId"])? != app["id"]
        || offer["connectionId"] != app["id"]
        || order["offerVersionId"] != offer["id"]
        || order["billing"] != offer["billing"]
        || order["currency"] != offer["currency"]
        || (!order["merchantId"].is_null() && app["merchantId"] != order["merchantId"])
    {
        return Err(Error::Identity);
    }
    let origin = api_origin(field(&order["environment"])?)?;
    let (client, token) = authenticate(origin, field(&app["clientId"])?, secret).await?;
    Api {
        client,
        token,
        origin,
    }
    .create(base, order, offer, app)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn creation_matches_provider_contract() {
        let output = std::process::Command::new("node")
            .arg("tests/creation.mjs")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let cases: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(cases.len(), 3);
        for case in cases {
            for corrupt in [false, true] {
                let mut steps: Vec<(String, u16, Value)> =
                    serde_json::from_value(case["steps"].clone()).unwrap();
                if corrupt {
                    if case["offer"]["billing"].is_null() {
                        steps.last_mut().unwrap().2["reply"]["purchase_units"][0]["custom_id"] =
                            json!("other");
                    } else {
                        let index = steps
                            .iter()
                            .position(|s| s.0 == "GET /v1/billing/plans/P ")
                            .unwrap();
                        steps.truncate(index + 1);
                        steps[index].2["reply"]["billing_cycles"][0]["pricing_scheme"]["fixed_price"]
                            ["value"] = json!("9999");
                    }
                }
                let (origin, task) = super::super::tests::server(steps);
                let (client, token) = authenticate(&origin, "app", "fixture").await.unwrap();
                let got = Api {
                    origin: &origin,
                    client,
                    token,
                }
                .create(
                    "https://shop.example.test/",
                    &case["order"],
                    &case["offer"],
                    &case["app"],
                )
                .await;
                task.join().unwrap();
                if corrupt {
                    assert_eq!(got, Err(Error::Identity))
                } else {
                    assert_eq!(got.unwrap(), case["expected"])
                }
            }
        }
    }
}
