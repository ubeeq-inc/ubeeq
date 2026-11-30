//! Product-neutral, self-hostable external integration connectors for Ubeeq.

pub mod cloudflare_r2;
pub mod cloudflare_registrar;
pub mod common;
pub mod listmonk;
pub mod mastodon;
pub mod peertube;
pub mod pixelfed;
pub mod resend;
pub mod stripe;
pub mod telegram;
pub mod threads;

pub use common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    MockTransport, OwnerModel, ReqwestTransport,
};
