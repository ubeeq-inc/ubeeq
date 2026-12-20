//! Server-side contracts for a configured, read-only Ubeeq-compatible host.
//! No connection to a remote instance is opened here. The host supplies a
//! trusted configuration and authorizes access to each requested space.
mod discovery;
mod inventory;

pub use discovery::{Exposure, Host, Settings};
pub use inventory::{PageRequest, Position, Target};

pub const DISCOVERY_PATH: &str = "/.well-known/ubeeq";
pub const CAPABILITIES_PATH: &str = "/ubeeq/v1/capabilities";
pub const INVENTORY_PATH: &str = "/ubeeq/v1/inventory";

/// Do not return raw configuration, query parameters or storage data in errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Configuration,
    Space,
    InvalidPage,
    InvalidRecord,
}
