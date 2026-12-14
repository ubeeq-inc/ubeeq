//! Use the real SDK for endpoint selection, credentials, signing, transport and
//! retries. Preserve wire-field presence after deserialization: generated Rust
//! defaults (notably missing Enabled=false) must not invent account evidence.
use crate::Client;
use aws_sdk_cognitoidentityprovider::{
    config::{
        ConfigBag, Intercept, RuntimeComponents,
        interceptors::AfterDeserializationInterceptorContextRef,
    },
    error::{ProvideErrorMetadata, SdkError},
};
use serde_json::Value;
use std::sync::{Arc, Mutex};
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    NotFound,
    Unavailable,
}
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Option<Value>>>);
impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OriginalCognitoResponse")
            .finish_non_exhaustive()
    }
}
impl Intercept for Capture {
    fn name(&self) -> &'static str {
        "OriginalCognitoResponse"
    }
    fn read_after_deserialization(
        &self,
        context: &AfterDeserializationInterceptorContextRef<'_>,
        _: &RuntimeComponents,
        _: &mut ConfigBag,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let value = context.response().body().bytes().and_then(|bytes| {
            if bytes.is_empty() {
                Some(serde_json::json!({}))
            } else {
                serde_json::from_slice(bytes).ok()
            }
        });
        *self
            .0
            .lock()
            .map_err(|_| "Cognito response evidence could not be retained")? = value;
        Ok(())
    }
}
fn response<T, E: ProvideErrorMetadata>(
    result: Result<T, SdkError<E>>,
    capture: Capture,
) -> Result<Value, Failure> {
    match result {
        Ok(_) => (),
        // A successful wire document can have omitted fields rejected by the
        // generated Rust output builder. Interpret the actual original fields
        // instead, retaining the existing Node adapter's validation/fallbacks.
        Err(e) if e.raw_response().is_some_and(|r| r.status().is_success()) => (),
        Err(e)
            if e.as_service_error().and_then(ProvideErrorMetadata::code)
                == Some("UserNotFoundException") =>
        {
            return Err(Failure::NotFound);
        }
        Err(_) => return Err(Failure::Unavailable),
    }
    capture
        .0
        .lock()
        .map_err(|_| Failure::Unavailable)?
        .take()
        .ok_or(Failure::Unavailable)
        // The Node SDK assigns its decoded top-level result into an output
        // object. Primitive documents cannot become a false/missing account
        // or authorization page; their interpreted fields remain absent.
        .map(|value| {
            if value.is_object() {
                value
            } else {
                serde_json::json!({})
            }
        })
}
fn struct_fields(mut value: Value, fields: &[&str]) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.retain(|key, v| fields.contains(&key.as_str()) && !v.is_null());
    }
    value
}
fn user_shape(value: Value, attributes: &str) -> Value {
    let mut value = struct_fields(
        value,
        &[
            "Username",
            attributes,
            "UserCreateDate",
            "UserLastModifiedDate",
            "Enabled",
            "UserStatus",
            "UserMFASettingList",
        ],
    );
    if let Some(attributes) = value.get_mut(attributes).and_then(Value::as_array_mut) {
        for value in attributes {
            *value = struct_fields(std::mem::take(value), &["Name", "Value"]);
        }
    }
    value
}
pub(crate) async fn user(client: &Client, pool: &str, id: &str) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .admin_get_user()
        .user_pool_id(pool)
        .username(id)
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    response(result, capture).map(|v| user_shape(v, "UserAttributes"))
}
pub(crate) async fn users(
    client: &Client,
    pool: &str,
    filter: &str,
    token: Option<&str>,
) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .list_users()
        .user_pool_id(pool)
        .filter(filter)
        .limit(60)
        .set_pagination_token(token.map(Into::into))
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    let mut value = struct_fields(response(result, capture)?, &["Users", "PaginationToken"]);
    if let Some(users) = value.get_mut("Users").and_then(Value::as_array_mut) {
        for value in users {
            *value = user_shape(std::mem::take(value), "Attributes");
        }
    }
    Ok(value)
}
pub(crate) async fn groups(
    client: &Client,
    pool: &str,
    user: &str,
    token: Option<&str>,
) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .admin_list_groups_for_user()
        .user_pool_id(pool)
        .username(user)
        .limit(60)
        .set_next_token(token.map(Into::into))
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    let mut value = struct_fields(response(result, capture)?, &["Groups", "NextToken"]);
    if let Some(groups) = value.get_mut("Groups").and_then(Value::as_array_mut) {
        for value in groups {
            crate::Timestamp::decode(value.get("CreationDate"))?;
            crate::Timestamp::decode(value.get("LastModifiedDate"))?;
            *value = struct_fields(std::mem::take(value), &["GroupName"]);
        }
    }
    Ok(value)
}

pub(crate) async fn pool_configuration(client: &Client, pool: &str) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .describe_user_pool()
        .user_pool_id(pool)
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    response(result, capture)
}
pub(crate) async fn clients(
    client: &Client,
    pool: &str,
    token: Option<String>,
) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .list_user_pool_clients()
        .user_pool_id(pool)
        .max_results(60)
        .set_next_token(token)
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    response(result, capture)
}
pub(crate) async fn application(client: &Client, pool: &str, id: &str) -> Result<Value, Failure> {
    let capture = Capture::default();
    let result = client
        .describe_user_pool_client()
        .user_pool_id(pool)
        .client_id(id)
        .customize()
        .interceptor(capture.clone())
        .send()
        .await;
    response(result, capture)
}
