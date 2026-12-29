//! Local DeviantArt publication planning. The caller authenticates the
//! actor, supplies a single complete, authoritative account snapshot, and
//! conditionally persists the result. There is no remote transport here.

pub mod folders;
pub mod gallery;
pub mod history;
pub mod inventory;
pub mod metadata;
pub mod readback;
