//! Verification of deployment-supplied executables before media startup. Digests
//! and codec requirements are caller policy; no downloads or product defaults.
use crate::{Error, tools::NativeTools};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

pub struct ReviewedTools {
    pub ffmpeg_path: PathBuf,
    pub ffprobe_path: PathBuf,
    pub ffmpeg_sha256: String,
    pub ffprobe_sha256: String,
    pub timeout_ms: u64,
    pub max_frame_width: u64,
}
#[derive(Clone, Copy)]
pub struct CodecRequirements {
    pub audio: bool,
    pub video: bool,
}
/// Constructible only by actual file/digest/codec verification. A tool witness
/// does not establish principal, storage, job or application-host readiness.
pub struct VerifiedTools {
    tools: NativeTools,
}
impl VerifiedTools {
    pub fn tools(&self) -> &NativeTools {
        &self.tools
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
const MAX_EXECUTABLE_BYTES: u64 = 256 * 1024 * 1024;
async fn verify_executable(path: &Path, expected: &str) -> Result<(), Error> {
    let before = tokio::fs::symlink_metadata(path).await?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        before.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    if !before.is_file()
        || before.file_type().is_symlink()
        || !executable
        || before.len() == 0
        || before.len() > MAX_EXECUTABLE_BYTES
    {
        return Err("Reviewed media executable is unavailable.".into());
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    let mut size = 0;
    loop {
        let n = file.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > MAX_EXECUTABLE_BYTES {
            return Err("Media executable differs from its reviewed digest.".into());
        }
        digest.update(&buffer[..n]);
    }
    let after = tokio::fs::symlink_metadata(path).await?;
    #[cfg(unix)]
    let same_identity = {
        use std::os::unix::fs::MetadataExt;
        before.ino() == after.ino()
            && before.dev() == after.dev()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
    };
    #[cfg(not(unix))]
    let same_identity = before.modified()? == after.modified()?;
    if hex(&digest.finalize()) != expected || before.len() != after.len() || !same_identity {
        return Err("Media executable differs from its reviewed digest.".into());
    }
    Ok(())
}
fn word(text: &str, target: &str) -> bool {
    // JavaScript's non-Unicode \b treats only ASCII letters/digits/underscore
    // as word characters, including around non-ASCII FFmpeg build descriptions.
    text.match_indices(target).any(|(start, s)| {
        let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        (start == 0 || !is_word(text.as_bytes()[start - 1]))
            && (start + s.len() == text.len() || !is_word(text.as_bytes()[start + s.len()]))
    })
}
/// Verify both digests before executing either tool. Version and encoder probes
/// are serial, bounded to five seconds and two MiB per pipe, matching startup.
pub async fn verify(
    configuration: ReviewedTools,
    requirements: CodecRequirements,
) -> Result<VerifiedTools, Error> {
    verify_executable(&configuration.ffmpeg_path, &configuration.ffmpeg_sha256).await?;
    verify_executable(&configuration.ffprobe_path, &configuration.ffprobe_sha256).await?;
    let inspector = NativeTools::new(
        configuration.ffmpeg_path.clone(),
        configuration.ffprobe_path.clone(),
        5000,
        configuration.max_frame_width,
    )?;
    let version = inspector.inspect_probe_version().await?;
    let encoders = inspector.inspect_encoders().await?;
    let version = String::from_utf8_lossy(&version);
    let encoders = String::from_utf8_lossy(&encoders);
    let prefix = "ffprobe version";
    let valid_version=version.strip_prefix(prefix).and_then(|s|s.chars().next()).is_some_and(|c|matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'));
    if !valid_version
        || requirements.audio && !word(&encoders, "libmp3lame")
        || requirements.video && (!word(&encoders, "libx264") || !word(&encoders, "aac"))
    {
        return Err("Reviewed media binaries lack required codecs.".into());
    }
    Ok(VerifiedTools {
        tools: NativeTools::new(
            configuration.ffmpeg_path,
            configuration.ffprobe_path,
            configuration.timeout_ms,
            configuration.max_frame_width,
        )?,
    })
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn tool(path: &Path, body: &[u8]) -> String {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        hex(&Sha256::digest(body))
    }
    fn configuration(dir: &Path, ffmpeg: &[u8], ffprobe: &[u8]) -> ReviewedTools {
        let f = dir.join("ffmpeg");
        let p = dir.join("ffprobe");
        ReviewedTools {
            ffmpeg_sha256: tool(&f, ffmpeg),
            ffprobe_sha256: tool(&p, ffprobe),
            ffmpeg_path: f,
            ffprobe_path: p,
            timeout_ms: 500,
            max_frame_width: 320,
        }
    }
    #[tokio::test]
    async fn verifies_real_files_digests_and_codecs() {
        let directory = tempfile::tempdir().unwrap();
        let c = configuration(
            directory.path(),
            b"#!/bin/sh\nprintf 'libmp3lame libx264 aac'\n",
            b"#!/bin/sh\nprintf 'ffprobe version fixture'\n",
        );
        assert!(
            verify(
                c,
                CodecRequirements {
                    audio: true,
                    video: true
                }
            )
            .await
            .is_ok()
        );
    }
    #[tokio::test]
    async fn rejects_links_nonexecutables_and_wrong_digests_before_execution() {
        let directory = tempfile::tempdir().unwrap();
        let c = configuration(
            directory.path(),
            b"#!/bin/sh\nexit 99\n",
            b"#!/bin/sh\nexit 99\n",
        );
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(&c.ffmpeg_path, &link).unwrap();
        assert!(verify_executable(&link, &c.ffmpeg_sha256).await.is_err());
        assert!(
            verify_executable(&c.ffmpeg_path, &"0".repeat(64))
                .await
                .is_err()
        );
        std::fs::set_permissions(&c.ffmpeg_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            verify_executable(&c.ffmpeg_path, &c.ffmpeg_sha256)
                .await
                .is_err()
        );
    }
    #[test]
    fn codec_tokens_follow_the_existing_ascii_word_boundaries() {
        for v in ["libx264", " libx264 ", "élibx264é"] {
            assert!(word(v, "libx264"));
        }
        for v in ["libx264rgb", "_libx264", "libx264_", "xxlibx264"] {
            assert!(!word(v, "libx264"));
        }
    }
}
