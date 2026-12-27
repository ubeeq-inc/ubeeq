//! Bounded media attachment primitives. No network, filesystem, or permissions.
//! A recognized signature is not a complete decoder or a safety assessment.

mod video;
pub use video::{Provider, Video, VideoError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    Pdf,
    Mp4,
    Webm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    Size,
    Mismatch,
}

impl File {
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Mp4 => "video/mp4",
            Self::Webm => "video/webm",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
        }
    }

    /// Inspect a previously bounded input, including the expected MIME if provided.
    pub fn inspect(
        bytes: &[u8],
        expected: Option<&str>,
        maximum: usize,
    ) -> Result<Self, FileError> {
        if bytes.is_empty() || bytes.len() > maximum {
            return Err(FileError::Size);
        }
        let kind = if matches!(
            bytes.get(..8),
            Some([b'%', b'P', b'D', b'F', b'-', b'1', b'.', b'0'..=b'9'] | b"%PDF-2.0")
        ) && bytes[bytes.len().saturating_sub(2048)..]
            .windows(5)
            .any(|w| w == b"%%EOF")
        {
            Self::Pdf
        } else if bytes.len() >= 16 && &bytes[4..8] == b"ftyp" {
            Self::Mp4
        } else if bytes.len() >= 8 && bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
            Self::Webm
        } else {
            return Err(FileError::Mismatch);
        };
        if expected.is_some_and(|mime| mime != kind.mime()) {
            return Err(FileError::Mismatch);
        }
        Ok(kind)
    }

    /// ASCII display label with a matching suffix. Never use it as an object key.
    /// Count UTF-16 units to preserve existing client display truncation.
    pub fn filename(self, name: &str) -> String {
        let mut label: String = name
            .encode_utf16()
            .take(145)
            .map(|c| match u8::try_from(c) {
                Ok(b) if b.is_ascii_alphanumeric() || b"_. ()-".contains(&b) => char::from(b),
                _ => '_',
            })
            .collect();
        if label.is_empty() {
            label.push_str("attachment");
        }
        let suffix = self.extension();
        if !label
            .rsplit_once('.')
            .is_some_and(|(_, x)| x.eq_ignore_ascii_case(suffix))
        {
            label.push('.');
            label.push_str(suffix);
        }
        label
    }
}
