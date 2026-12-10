//! Explicit deployment-supplied FFmpeg/FFprobe executables. No binaries are
//! downloaded and no shell is used. Only owned local file paths reach the tools.
use crate::{Error, processing::MediaTools};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Clone)]
pub struct NativeTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    timeout: Duration,
    max_frame_width: u64,
}
fn integer(v: &Value, min: f64) -> bool {
    v.as_f64()
        .is_some_and(|n| n.fract() == 0. && n >= min && n <= 9_007_199_254_740_991.)
}
fn js(v: &Value) -> Result<String, Error> {
    Ok(ryu_js::Buffer::new()
        .format(v.as_f64().ok_or("A numeric tool limit is required")?)
        .to_owned())
}
fn local(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err("Video tools require absolute local file paths".into());
    }
    Ok(())
}
impl NativeTools {
    pub fn new(
        ffmpeg: PathBuf,
        ffprobe: PathBuf,
        timeout_ms: u64,
        max_frame_width: u64,
    ) -> Result<Self, Error> {
        if ffmpeg.as_os_str().is_empty() || ffprobe.as_os_str().is_empty() {
            return Err("Explicit FFmpeg and FFprobe paths are required".into());
        }
        if timeout_ms == 0
            || timeout_ms > 9_007_199_254_740_991
            || !(2..=9_007_199_254_740_991).contains(&max_frame_width)
        {
            return Err("Invalid tool timeout or frame width".into());
        }
        Ok(Self {
            ffmpeg,
            ffprobe,
            timeout: Duration::from_millis(timeout_ms),
            max_frame_width,
        })
    }
    async fn execute(&self, mut command: Command, max_buffer: u64) -> Result<Vec<u8>, Error> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = child.stdout.take().ok_or("Missing media tool stdout")?;
        let stderr = child.stderr.take().ok_or("Missing media tool stderr")?;
        let run = async {
            let (out, err) = tokio::try_join!(
                read_stream(stdout, max_buffer),
                read_stream(stderr, max_buffer)
            )?;
            let _ = err;
            if !child.wait().await?.success() {
                return Err::<Vec<u8>, Error>("Media tool failed".into());
            }
            Ok(out)
        };
        match tokio::time::timeout(self.timeout, run).await {
            Ok(Ok(out)) => Ok(out),
            result => {
                let _ = child.kill().await;
                match result {
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err("Media tool timed out".into()),
                    _ => unreachable!(),
                }
            }
        }
    }
    pub(crate) async fn inspect_probe_version(&self) -> Result<Vec<u8>, Error> {
        let mut command = Command::new(&self.ffprobe);
        command.arg("-version");
        self.execute(command, 2 * 1024 * 1024).await
    }
    pub(crate) async fn inspect_encoders(&self) -> Result<Vec<u8>, Error> {
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-hide_banner", "-encoders"]);
        self.execute(command, 2 * 1024 * 1024).await
    }
    /// Encode a private local audio source to the existing MP3 command contract.
    pub async fn encode_audio_file(
        &self,
        source: &Path,
        target: &Path,
        limits: &Value,
    ) -> Result<(), Error> {
        local(source)?;
        local(target)?;
        if !integer(&limits["streamIndex"], 0.)
            || !limits["maxDurationSeconds"]
                .as_f64()
                .is_some_and(|v| v.is_finite() && v > 0.)
            || !integer(&limits["maxOutputBytes"], 1.)
        {
            return Err("Invalid audio encoding limits.".into());
        }
        let mut command = Command::new(&self.ffmpeg);
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(source)
            .args([
                "-map",
                &format!("0:{}", js(&limits["streamIndex"])?),
                "-vn",
                "-sn",
                "-dn",
                "-map_metadata",
                "-1",
                "-map_metadata:s:a",
                "-1",
                "-map_chapters",
                "-1",
                "-t",
                &js(&limits["maxDurationSeconds"])?,
                "-ac",
                "2",
                "-ar",
                "44100",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "128k",
                "-threads",
                "1",
                "-fs",
                &js(&limits["maxOutputBytes"])?,
                "-f",
                "mp3",
                "-n",
            ])
            .arg(target);
        self.execute(command, 1024 * 1024).await?;
        Ok(())
    }
    pub async fn encode_video_file(
        &self,
        source: &Path,
        target: &Path,
        limits: &Value,
    ) -> Result<(), Error> {
        local(source)?;
        local(target)?;
        if !limits["maxDurationSeconds"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v > 0.)
            || !["maxOutputBytes", "maxWidth", "maxHeight"]
                .iter()
                .all(|k| integer(&limits[*k], 1.))
            || limits["maxWidth"].as_f64().unwrap() < 2.
            || limits["maxHeight"].as_f64().unwrap() < 2.
            || !limits["hasAudio"].is_boolean()
        {
            return Err("Invalid video encoding limits.".into());
        }
        match tokio::fs::symlink_metadata(target).await {
            Ok(_) => return Err("Video output already exists.".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut command = Command::new(&self.ffmpeg);
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(source)
            .args(["-map", "0:v:0"]);
        if limits["hasAudio"] == true {
            command.args([
                "-map", "0:a:0", "-c:a", "aac", "-b:a", "128k", "-ac", "2", "-ar", "48000",
            ]);
        } else {
            command.arg("-an");
        }
        command.args(["-sn","-dn","-map_metadata","-1","-map_metadata:s","-1","-map_chapters","-1","-t",&js(&limits["maxDurationSeconds"])? ,"-vf",&format!("scale=w=min(iw\\,{}):h=min(ih\\,{}):force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1",js(&limits["maxWidth"])? ,js(&limits["maxHeight"])?),"-c:v","libx264","-preset","veryfast","-crf","23","-pix_fmt","yuv420p","-r","30","-threads","1","-fs",&js(&limits["maxOutputBytes"])? ,"-movflags","+faststart","-f","mp4","-n"]).arg(target);
        self.execute(command, 1024 * 1024).await?;
        Ok(())
    }
}
async fn read_stream(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    max: u64,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    (&mut stream)
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > max {
        return Err("Media tool output exceeded its limit".into());
    }
    Ok(bytes)
}
impl MediaTools for NativeTools {
    async fn probe(&self, path: &Path) -> Result<Value, Error> {
        local(path)?;
        let mut command = Command::new(&self.ffprobe);
        command
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_format",
                "-show_streams",
                "-of",
                "json",
            ])
            .arg(path);
        Ok(serde_json::from_slice(
            &self.execute(command, 4 * 1024 * 1024).await?,
        )?)
    }
    async fn encode_audio(
        &self,
        source: &Path,
        target: &Path,
        limits: &Value,
    ) -> Result<(), Error> {
        self.encode_audio_file(source, target, limits).await
    }
    async fn encode_video(
        &self,
        source: &Path,
        target: &Path,
        limits: &Value,
    ) -> Result<(), Error> {
        self.encode_video_file(source, target, limits).await
    }
    async fn extract_frame(
        &self,
        source: &Path,
        target: &Path,
        timestamp_ms: u64,
    ) -> Result<(), Error> {
        local(source)?;
        local(target)?;
        if timestamp_ms > 9_007_199_254_740_991 {
            return Err("Frame timestamp must be non-negative integer milliseconds".into());
        }
        let seconds = format!("{}.{:03}", timestamp_ms / 1000, timestamp_ms % 1000);
        let mut command = Command::new(&self.ffmpeg);
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-ss",
                &seconds,
                "-i",
            ])
            .arg(source)
            .args([
                "-frames:v",
                "1",
                "-map_metadata",
                "-1",
                "-vf",
                &format!("scale=min({}\\,iw):-2", self.max_frame_width),
                "-q:v",
                "3",
                "-y",
            ])
            .arg(target);
        self.execute(command, 4 * 1024 * 1024).await?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn drains_both_pipes_and_enforces_each_bound_and_exit_status() {
        let tools = NativeTools::new("/bin/sh".into(), "/bin/sh".into(), 1000, 320).unwrap();
        let command = |script: &str| {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", script]);
            c
        };
        assert_eq!(
            tools
                .execute(command("printf data; printf okay >&2"), 4)
                .await
                .unwrap(),
            b"data"
        );
        assert!(tools.execute(command("printf extra"), 4).await.is_err());
        assert!(tools.execute(command("printf extra >&2"), 4).await.is_err());
        assert!(tools.execute(command("exit 7"), 4).await.is_err());
    }
    #[tokio::test]
    async fn timeout_terminates_and_reaps_the_tool() {
        let tools = NativeTools::new("/bin/sleep".into(), "/bin/sleep".into(), 20, 320).unwrap();
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        let started = std::time::Instant::now();
        assert!(tools.execute(command, 4).await.is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
    #[tokio::test]
    async fn cancellation_kills_the_running_tool() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("pid");
        let tools = NativeTools::new("/bin/sh".into(), "/bin/sh".into(), 30_000, 320).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "printf '%s' \"$$\" > \"$1\"; exec /bin/sleep 30",
                "fixture",
            ])
            .arg(&marker);
        let mut future = Box::pin(tools.execute(command, 4));
        let pid=tokio::time::timeout(Duration::from_secs(5),async {
            tokio::select! {
                _=&mut future=>panic!("Expected a running tool"),
                pid=async {loop{if let Ok(pid)=tokio::fs::read_to_string(&marker).await && !pid.is_empty(){break pid;}tokio::time::sleep(Duration::from_millis(1)).await;}}=>pid,
            }
        }).await.unwrap();
        drop(future);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = Command::new("/bin/kill")
                    .args(["-0", &pid])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await
                    .unwrap();
                if !status.success() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn existing_video_output_is_preserved_before_tool_execution() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let target = directory.path().join("video.mp4");
        tokio::fs::write(&target, b"owned-existing-output")
            .await
            .unwrap();
        let tools = NativeTools::new(
            "/nonexistent/ffmpeg".into(),
            "/nonexistent/ffprobe".into(),
            1000,
            320,
        )
        .unwrap();
        let error=tools.encode_video_file(&source,&target,&serde_json::json!({"maxDurationSeconds":1,"maxOutputBytes":1000,"maxWidth":64,"maxHeight":64,"hasAudio":false})).await.unwrap_err();
        assert_eq!(error.to_string(), "Video output already exists.");
        assert_eq!(
            tokio::fs::read(&target).await.unwrap(),
            b"owned-existing-output"
        );
    }
}
