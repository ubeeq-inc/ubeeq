//! Vimeo provider requests for Rust workers.

pub mod admission;
pub mod outcome;
pub mod playback;
pub mod upload;
pub mod video;

pub type Error = Box<dyn std::error::Error + Send + Sync + 'static>;
