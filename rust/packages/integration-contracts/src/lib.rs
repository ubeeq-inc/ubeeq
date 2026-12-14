//! Brand-neutral Rust contracts, opaque IDs, OpenAPI-aligned DTOs,
//! 22 tagged operation schemas, step outcomes, and split adapter traits.
//!
//! This crate intentionally has zero dependencies on AWS Lambda, AWS SDKs,
//! HTTP client libraries, async runtimes, or commercial billing crates.

pub mod adapter;
pub mod dto;
pub mod enums;
pub mod error;
pub mod ids;
pub mod operations;
pub mod outcome;

pub use adapter::*;
pub use dto::*;
pub use enums::*;
pub use error::*;
pub use ids::*;
pub use operations::*;
pub use outcome::*;
