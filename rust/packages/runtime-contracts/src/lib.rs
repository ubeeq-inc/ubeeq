//! Shared plain-JSON identities and structured runtime failures. These are
//! compatibility formats, never authority, current policy or effect evidence.
pub mod identity;
use serde_json::{Value, json};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone)]
pub struct Error {
    pub code: Option<String>,
    pub status: Option<u16>,
    pub message: String,
}
impl Error {
    pub fn external(message: impl Into<String>) -> Self {
        Self {
            code: None,
            status: None,
            message: message.into(),
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"code":self.code,"status":self.status,"message":self.message})
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
