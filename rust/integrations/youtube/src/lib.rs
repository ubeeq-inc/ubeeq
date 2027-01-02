//! YouTube channel inventory and resumable uploads. The host owns identity, credential custody,
//! source verification, leases and durable checkpoints. Always fence the
//! initiation **before** sending it. Reconcile an uncertain start separately.
#![forbid(unsafe_code)]
mod client;
mod error;
mod grants;
mod http;
mod inventory;
mod metadata;
mod session;
mod transfer;

pub use client::{Client, Progress};
pub use error::{Code, Error};
pub use grants::{Access, Application, Channel, Grant, READ_SCOPE, UPLOAD_SCOPE, WRITE_SCOPE};
pub use http::{Https, Reply, Request, Transport, TransportError};
pub use inventory::{
    ChannelInventory, CommentPage, InventoryComment, InventoryPlaylist, InventoryVideo,
    MembershipPage, PlaylistPage, UploadPage,
};
pub use metadata::{Metadata, Privacy, Verification, Video};
pub use session::Session;
pub use transfer::{Budget, Source, TransferError};

pub const CHUNK_UNIT: usize = 256 * 1024;
pub const MAX_CHUNK: usize = 8 * 1024 * 1024;
pub const MAX_CHUNKS: usize = 8;
pub const MAX_RESPONSE: usize = 256 * 1024;

fn check_size(size: u64) -> Result<(), Error> {
    if (1..=9_007_199_254_740_991).contains(&size) {
        Ok(())
    } else {
        Err(Code::InvalidInput.into())
    }
}
