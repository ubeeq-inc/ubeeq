//! Native command boundary for owned sequence attempts. No shell or downloaded
//! executable is used; stdout/stderr are drained concurrently with fixed bounds.
use super::{SequenceTools, Tool};
use crate::Error;
use crate::bounded_process::{self, Cancellation, FailureKind, Limits, Stderr, Stdout};
#[cfg(test)]
use std::process::Stdio;
use std::{ffi::OsString, path::PathBuf, time::Duration};
#[cfg(test)]
use tokio::process::Command;
#[derive(Debug)]
pub struct CommandError {
    pub message: String,
    pub stderr: Vec<u8>,
}
impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for CommandError {}
#[derive(Clone)]
pub struct NativeSequenceTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    timeout: Duration,
    #[cfg(test)]
    spawn_pid: Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,
}
impl NativeSequenceTools {
    /// Executable paths and timeout come from trusted host composition. Source
    /// assets never supply paths or arguments. A host must qualify these tools.
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf, timeout_ms: u64) -> Result<Self, Error> {
        if ffmpeg.as_os_str().is_empty() || ffprobe.as_os_str().is_empty() || timeout_ms == 0 {
            return Err("Configured sequence tools and a bounded timeout are required".into());
        }
        Ok(Self {
            ffmpeg,
            ffprobe,
            timeout: Duration::from_millis(timeout_ms),
            #[cfg(test)]
            spawn_pid: None,
        })
    }
}
impl SequenceTools for NativeSequenceTools {
    async fn execute(&self, tool: Tool, args: &[OsString]) -> Result<Vec<u8>, CommandError> {
        let path = match tool {
            Tool::Probe => &self.ffprobe,
            Tool::Encode => &self.ffmpeg,
        };
        let control = Cancellation::default();
        let result = bounded_process::run_owned(
            path,
            args,
            Limits {
                timeout: self.timeout,
                terminate_grace: Duration::ZERO,
                stdout: Stdout::Capture {
                    maximum_bytes: 1024 * 1024,
                },
                stderr: Stderr::Capture {
                    maximum_bytes: 1024 * 1024,
                },
            },
            &control,
            |_| {},
            |id| {
                #[cfg(test)]
                if let Some(pid) = &self.spawn_pid {
                    pid.store(id, std::sync::atomic::Ordering::Release);
                }
                #[cfg(not(test))]
                let _ = id;
            },
        )
        .await;
        result
            .map(|output| output.stdout)
            .map_err(|error| CommandError {
                message: match error.kind {
                    FailureKind::Start => format!(
                        "Could not start sequence tool: {}",
                        error.detail.unwrap_or_default()
                    ),
                    FailureKind::TimedOut => "Sequence tool timed out".into(),
                    FailureKind::CaptureLimit
                    | FailureKind::StderrLimit
                    | FailureKind::ProgressLimit => {
                        "Sequence tool output exceeds buffer limit".into()
                    }
                    FailureKind::Exit { .. } => "Sequence tool failed".into(),
                    FailureKind::Io | FailureKind::Wait => error
                        .detail
                        .unwrap_or_else(|| "Sequence tool I/O failed".into()),
                    FailureKind::Cancelled => "Sequence tool cancelled".into(),
                    FailureKind::Configuration => "Invalid sequence tool configuration".into(),
                },
                stderr: error.stderr,
            })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn script(body: &str) -> (tempfile::TempDir, NativeSequenceTools, PathBuf) {
        let root = crate::attempt::directory("sequence-command-test-", None).unwrap();
        let path = root.path().join("tool");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        // Parallel process creation can briefly inherit another test's writable
        // fixture descriptor before exec closes it. Executing that new file on
        // Linux then fails with ETXTBSY. Use the installed interpreter as the
        // executable and the closed fixture as an ordinary read-only argument.
        // Production tool execution and all output/lifetime assertions stay the
        // same; no spawn failure is retried or accepted by the test.
        let tools = NativeSequenceTools::new("/bin/sh".into(), "/bin/sh".into(), 5000).unwrap();
        (root, tools, path)
    }
    #[tokio::test]
    async fn concurrent_pipes_are_bounded_individually() {
        let (_root, tools, path) = script("head -c 600000 /dev/zero; head -c 600000 /dev/zero >&2");
        assert_eq!(
            tools
                .execute(Tool::Probe, &[path.into_os_string()])
                .await
                .unwrap()
                .len(),
            600000
        );
        for fd in [1, 2] {
            let (_root, tools, path) = script(&format!("head -c 1048577 /dev/zero >&{fd}"));
            let error = tools
                .execute(Tool::Probe, &[path.into_os_string()])
                .await
                .unwrap_err();
            assert!(error.message.contains("buffer limit"));
            assert!(error.stderr.len() <= 1024 * 1024);
        }
    }
    #[tokio::test]
    async fn existing_operator_path_resolution_and_exit_errors_stay_compatible() {
        let tools = NativeSequenceTools::new("sh".into(), "sh".into(), 5000).unwrap();
        assert_eq!(
            tools
                .execute(
                    Tool::Probe,
                    &["-c".into(), "printf actual-path-resolution".into()]
                )
                .await
                .unwrap(),
            b"actual-path-resolution"
        );
        let error = tools
            .execute(
                Tool::Encode,
                &["-c".into(), "printf actual-stderr >&2; exit 7".into()],
            )
            .await
            .unwrap_err();
        assert_eq!(error.message, "Sequence tool failed");
        assert_eq!(error.stderr, b"actual-stderr");
    }
    #[tokio::test]
    async fn failure_preserves_stderr_for_the_explicit_parser_fence() {
        let (_root, tools, path) = script(
            "printf '%s\\n' \"Unrecognized option '/filter_complex'.\" 'Error splitting the argument list: Option not found' >&2; exit 7",
        );
        let error = tools
            .execute(Tool::Encode, &[path.into_os_string()])
            .await
            .unwrap_err();
        assert!(super::super::legacy_rejection(&error.stderr));
    }
    async fn gone(pid: &str) -> bool {
        for _ in 0..100 {
            if !Command::new("/bin/kill")
                .args(["-0", pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .unwrap()
                .success()
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }
    #[tokio::test]
    async fn cancellation_kills_the_started_native_process() {
        let (_root, tools, path) = script("printf '%s' \"$$\" > \"$0.pid\"; exec /bin/sleep 30");
        let marker = path.with_extension("pid");
        let args = [path.into_os_string()];
        let mut future = Box::pin(tools.execute(Tool::Encode, &args));
        let pid=tokio::time::timeout(Duration::from_secs(5),async{
            loop{tokio::select!{r=&mut future=>panic!("tool ended before cancellation: {r:?}"),_ = tokio::time::sleep(Duration::from_millis(10))=>{if let Ok(pid)=tokio::fs::read_to_string(&marker).await{break pid;}}}}
        }).await.unwrap();
        assert!(pid.parse::<u32>().unwrap() > 1);
        drop(future);
        assert!(gone(&pid).await);
    }
    #[tokio::test]
    async fn execution_timeout_kills_and_reaps_the_native_process() {
        let (_root, mut tools, path) = script("exec /bin/sleep 30");
        let pid = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        tools.spawn_pid = Some(pid.clone());
        tools.timeout = Duration::from_millis(100);
        let error = tools
            .execute(Tool::Encode, &[path.into_os_string()])
            .await
            .unwrap_err();
        assert!(error.message.contains("timed out"));
        // Observe the actual Child ID rather than assuming the shell writes a
        // marker before a valid execution timeout can expire during startup.
        let pid = pid.load(std::sync::atomic::Ordering::Acquire);
        assert!(pid > 1);
        assert!(gone(&pid.to_string()).await);
    }
}
