//! Pure native Collection decisions. A host authorizes the Creator,
//! resolves a current inventory in one cell, and checks entitlement
//! and asset custody separately. Planning never grants media access.
mod native;
mod publication;
pub use native::Native;
pub mod volume;
pub use publication::*;
pub use ubeeq_ecmascript_date::{LocalTime, Utc};
