//! Hosting protocols for already approved, immutable website artifacts.
//! The caller owns tenant scope, durable checkpoints, and access revocation.
pub mod netlify;
pub mod probe;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidTarget,
    GitConflict,
    InvalidArtifact,
    InvalidResponse,
    MissingAuthorization,
    RateLimited(Option<u64>),
    Rejected,
    Unknown,
    Processing,
    Drift,
    Fenced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub release_id: String,
    pub previous_release_id: String,
}

/// Implementations must use a durable conditional write. A failed guard
/// prevents the corresponding side effect, even on resumed attempts.
pub trait Journal: Sync {
    /// Reserve creation for this attempt before the request. If its response
    /// is lost, suppress further creates until the draft is reconciled.
    fn begin_draft(
        &self,
        marker: &str,
        previous_release_id: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn before_upload(&self) -> impl Future<Output = Result<(), Error>> + Send;
    fn save(&self, draft: &Draft) -> impl Future<Output = Result<(), Error>> + Send;
    /// Atomically reauthorize and claim the one permitted activation.
    fn arm(&self, draft: &Draft) -> impl Future<Output = Result<(), Error>> + Send;
}
