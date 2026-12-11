//! Preserve actual buffered SDK responses when its generated schema cannot
//! decode a provider reply. This is wire evidence, not a successful SDK result.
use aws_smithy_runtime_api::{
    box_error::BoxError,
    client::{
        interceptors::{Intercept, context::AfterDeserializationInterceptorContextRef},
        runtime_components::RuntimeComponents,
    },
};
use aws_smithy_types::{body::SdkBody, config_bag::ConfigBag};
use std::sync::{Arc, Mutex};

pub struct ObservedResponse {
    pub status: u16,
    body: SdkBody,
}
impl ObservedResponse {
    pub fn body(&self) -> &[u8] {
        self.body
            .bytes()
            .expect("Observed response is an actual buffered SDK body")
    }
}
impl Clone for ObservedResponse {
    fn clone(&self) -> Self {
        Self {
            status: self.status,
            body: self
                .body
                .try_clone()
                .expect("Buffered SDK bodies retain their original immutable bytes"),
        }
    }
}
impl std::fmt::Debug for ObservedResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObservedResponse")
            .field("status", &self.status)
            .field("byte_length", &self.body().len())
            .finish()
    }
}
impl PartialEq for ObservedResponse {
    fn eq(&self, other: &Self) -> bool {
        self.status == other.status && self.body() == other.body()
    }
}
impl Eq for ObservedResponse {}
#[derive(Clone, Debug, Default)]
pub(super) struct Capture(Arc<Mutex<Option<ObservedResponse>>>);
impl Capture {
    pub(super) fn take(&self) -> Option<ObservedResponse> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}
impl Intercept for Capture {
    fn name(&self) -> &'static str {
        "ObservedConverseReply"
    }
    fn read_after_deserialization(
        &self,
        context: &AfterDeserializationInterceptorContextRef<'_>,
        _: &RuntimeComponents,
        _: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        let response = context.response();
        if response.body().bytes().is_some() {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) =
                response.body().try_clone().map(|body| ObservedResponse {
                    status: response.status().as_u16(),
                    body,
                });
        }
        Ok(())
    }
}
