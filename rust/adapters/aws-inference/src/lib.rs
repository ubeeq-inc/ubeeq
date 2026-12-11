//! Provider-neutral Bedrock Converse transport and accepted-call lifetime.
//!
//! The host owns credentials, model selection, prompts, tool schemas, admission
//! and durable attempt/accounting records. This adapter grants none of those
//! authorities. A correlation key is not provider idempotency: an interrupted
//! inference must be reconciled by the host rather than silently regenerated.
pub use aws_sdk_bedrockruntime as sdk;
pub mod node_wire;
mod observed;
use aws_smithy_runtime_api::client::interceptors::SharedInterceptor;
pub use observed::ObservedResponse;
use sdk::{
    error::ProvideErrorMetadata,
    operation::converse::{ConverseOutput, builders::ConverseInputBuilder},
};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Notify, oneshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Closed,
    Configuration,
    Timeout,
    Sdk,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    /// An actual returned HTTP status, never an inference that no effect ran.
    pub http_status: Option<u16>,
    pub service_code: Option<String>,
    pub message: String,
    /// Actual buffered response retained even when the generated SDK schema
    /// rejects it. Caller policy must validate it; it is never SDK success.
    pub observed_response: Option<ObservedResponse>,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}
fn failure(kind: FailureKind, message: &str) -> Failure {
    Failure {
        kind,
        http_status: None,
        service_code: None,
        message: message.into(),
        observed_response: None,
    }
}
pub type Result<T> = std::result::Result<T, Failure>;
pub type Call = Pin<Box<dyn Future<Output = Result<ConverseOutput>> + Send + 'static>>;
pub struct Reply {
    pub output: ConverseOutput,
    pub response: Option<ObservedResponse>,
}
pub type ObservedCall = Pin<Box<dyn Future<Output = Result<Reply>> + Send + 'static>>;

struct State {
    client: Option<sdk::Client>,
    closed: bool,
    active: usize,
}
struct Inner {
    state: Mutex<State>,
    changed: Notify,
}
struct Accepted(Arc<Inner>);
impl Drop for Accepted {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active -= 1;
        if state.closed && state.active == 0 {
            state.client.take();
        }
        drop(state);
        self.0.changed.notify_waiters();
    }
}

/// Cloneable handles share one admission/drain lifetime. They do not share
/// durable attempt identity or grant permission to retry a billed operation.
#[derive(Clone)]
pub struct Converse(Arc<Inner>);
#[cfg(test)]
mod tests;
impl Converse {
    /// Construct the owned service client from the host's trusted SDK settings.
    /// This path forces one attempt even when the supplied builder has retries.
    pub fn owned(builder: sdk::config::Builder) -> Self {
        Self::shared(sdk::Client::from_conf(
            builder
                .retry_config(sdk::config::retry::RetryConfig::standard().with_max_attempts(1))
                .build(),
        ))
    }
    /// The caller owns this client and its retry/transport policy. Closing the
    /// adapter releases its clone; the caller's original client stays usable.
    pub fn shared(client: sdk::Client) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                client: Some(client),
                closed: false,
                active: 0,
            }),
            changed: Notify::new(),
        }))
    }
    /// Admit synchronously and execute the real SDK request on the current Tokio
    /// runtime. Dropping this waiter does not abort or forget an accepted call.
    /// Its explicit deadline still applies. The host must durably record paid
    /// intent before calling this method and drain before stopping its runtime.
    #[must_use = "The accepted inference starts when send is called; retain its result or drain the adapter"]
    pub fn send(&self, input: ConverseInputBuilder, timeout: Duration) -> Call {
        self.send_with_interceptors(input, timeout, Vec::new())
    }
    /// Per-call SDK customization, executed by the real SDK before signing and
    /// dispatch. The host owns any compatibility policy in these interceptors.
    /// Admission and drain have exactly the same lifetime as `send`.
    pub fn send_with_interceptors(
        &self,
        input: ConverseInputBuilder,
        timeout: Duration,
        interceptors: Vec<SharedInterceptor>,
    ) -> Call {
        let call = self.send_observed(input, timeout, interceptors);
        Box::pin(async move { call.await.map(|reply| reply.output) })
    }
    /// Retain the actual buffered response alongside the actual SDK result for
    /// hosts qualifying a previous protocol/decoder contract. A failed SDK
    /// decode stays an error with its observed response; it is never promoted
    /// to a successful SDK output.
    pub fn send_observed(
        &self,
        input: ConverseInputBuilder,
        timeout: Duration,
        interceptors: Vec<SharedInterceptor>,
    ) -> ObservedCall {
        if timeout.is_zero() || tokio::time::Instant::now().checked_add(timeout).is_none() {
            return Box::pin(async {
                Err(failure(
                    FailureKind::Configuration,
                    "An explicit nonzero representable inference deadline is required.",
                ))
            });
        }
        let (client, accepted) = {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return Box::pin(async {
                    Err(failure(
                        FailureKind::Closed,
                        "Inference admission is closed.",
                    ))
                });
            }
            let Some(next) = state.active.checked_add(1) else {
                return Box::pin(async {
                    Err(failure(
                        FailureKind::Configuration,
                        "Inference lifetime capacity is unavailable.",
                    ))
                });
            };
            let client = state
                .client
                .as_ref()
                .expect("An open inference lifetime owns its service client")
                .clone();
            state.active = next;
            (client, Accepted(self.0.clone()))
        };
        let (reply, result) = oneshot::channel();
        tokio::spawn(async move {
            let capture = observed::Capture::default();
            let operation = async {
                let input = input
                    .build()
                    .map_err(|e| failure(FailureKind::Sdk, &e.to_string()))?;
                // Copy every field of the exact pinned SDK input into its
                // customizable builder; no application schema or policy here.
                let request = client
                    .converse()
                    .set_model_id(input.model_id)
                    .set_messages(input.messages)
                    .set_system(input.system)
                    .set_inference_config(input.inference_config)
                    .set_tool_config(input.tool_config)
                    .set_guardrail_config(input.guardrail_config)
                    .set_additional_model_request_fields(input.additional_model_request_fields)
                    .set_prompt_variables(input.prompt_variables)
                    .set_additional_model_response_field_paths(
                        input.additional_model_response_field_paths,
                    )
                    .set_request_metadata(input.request_metadata)
                    .set_performance_config(input.performance_config)
                    .set_service_tier(input.service_tier)
                    .set_output_config(input.output_config);
                let mut request = request.customize().interceptor(capture.clone());
                for interceptor in interceptors {
                    request = request.interceptor(interceptor);
                }
                request.send().await.map_err(|error| Failure {
                    kind: FailureKind::Sdk,
                    http_status: error.raw_response().map(|r| r.status().as_u16()),
                    service_code: error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::code)
                        .map(Into::into),
                    message: error
                        .as_service_error()
                        .and_then(ProvideErrorMetadata::message)
                        .map(Into::into)
                        .unwrap_or_else(|| error.to_string()),
                    observed_response: capture.take(),
                })
            };
            let output = match tokio::time::timeout(timeout, operation).await {
                Ok(Ok(output)) => Ok(Reply {
                    output,
                    response: capture.take(),
                }),
                Ok(Err(error)) => Err(error),
                Err(_) => Err(failure(
                    FailureKind::Timeout,
                    "The accepted inference exceeded its deadline; its remote outcome may be unknown.",
                )),
            };
            let _ = reply.send(output);
            drop(client);
            drop(accepted);
        });
        Box::pin(async move {
            result.await.map_err(|_| {
                failure(
                    FailureKind::Sdk,
                    "The accepted inference task ended without a confirmed result.",
                )
            })?
        })
    }
    /// Close admission immediately, then wait for all original accepted calls.
    /// No abort, retry or replacement generation is introduced by shutdown.
    /// Multiple callers may await the same lifetime without losing a wakeup.
    pub fn close(&self) -> impl Future<Output = ()> + Send + 'static {
        {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            if state.active == 0 {
                state.client.take();
            }
        }
        let inner = self.0.clone();
        async move {
            loop {
                let changed = inner.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if inner.state.lock().unwrap_or_else(|e| e.into_inner()).active == 0 {
                    return;
                }
                changed.await;
            }
        }
    }
}
