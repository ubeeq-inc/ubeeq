//! Bounded, cancellable execution of operator-supplied local media tools.
//! No shell, download, durable state, retry, or source authority is provided.
use std::{collections::VecDeque, ffi::OsString, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::watch,
    time::Instant,
};

/// Cancellation is a process control signal, not a saved job or permission.
#[derive(Clone, Debug)]
pub struct Cancellation(watch::Sender<bool>);
impl Default for Cancellation {
    fn default() -> Self {
        Self(watch::channel(false).0)
    }
}
impl Cancellation {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
    async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        loop {
            if *receiver.borrow_and_update() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Stdout {
    Capture {
        maximum_bytes: usize,
    },
    /// Complete LF-delimited lines, excluding LF. The caller interprets keys.
    Lines {
        maximum_pending_bytes: usize,
    },
}
#[derive(Clone, Copy, Debug)]
pub enum Stderr {
    Capture { maximum_bytes: usize },
    Tail { maximum_bytes: usize },
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub timeout: Duration,
    pub terminate_grace: Duration,
    pub stderr: Stderr,
    pub stdout: Stdout,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Configuration,
    Start,
    Io,
    /// Waiting itself failed; process exit/reaping could not be established.
    Wait,
    CaptureLimit,
    StderrLimit,
    ProgressLimit,
    Cancelled,
    TimedOut,
    Exit {
        code: Option<i32>,
    },
}
#[derive(Debug)]
pub struct Failure {
    pub kind: FailureKind,
    /// Observed raw stderr bytes, independently bounded by the chosen policy.
    pub stderr: Vec<u8>,
    pub detail: Option<String>,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Media process {:?}", self.kind)
    }
}
impl std::error::Error for Failure {}
#[derive(Debug)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

// Retain the child until all pipes close. In particular, do not reap a group
// leader while its descendants still hold a pipe: its process ID must stay
// reserved until group termination is no longer needed.
struct OwnedChild {
    child: Child,
    group: Option<u32>,
}
impl OwnedChild {
    fn signal(&mut self, force: bool) {
        #[cfg(unix)]
        if let Some(group) = self.group {
            // SAFETY: group comes only from this child's newly created group;
            // the owned, unreaped child reserves its ID for this lifetime.
            unsafe {
                libc::kill(
                    -(group as libc::pid_t),
                    if force { libc::SIGKILL } else { libc::SIGTERM },
                );
            }
        }
        #[cfg(not(unix))]
        {
            let _ = force;
            let _ = self.child.start_kill();
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.signal(true);
    }
}

/// Execute exact arguments without a shell. A dropped future requests forced
/// termination of the owned child (and its Unix process group). Hosts needing waiter-independent work
/// must own and drain the operation themselves. Cancellation/timeout drain both
/// pipes and reap the child; force termination follows the supplied grace.
/// No command is retried, including on ambiguous failure.
pub async fn run(
    executable: &Path,
    arguments: &[OsString],
    limits: Limits,
    cancellation: &Cancellation,
    on_line: impl FnMut(&[u8]),
) -> Result<Output, Failure> {
    if !executable.is_absolute() {
        return Err(Failure {
            kind: FailureKind::Configuration,
            stderr: Vec::new(),
            detail: None,
        });
    }
    run_owned(executable, arguments, limits, cancellation, on_line, |_| {}).await
}

// The existing sequence adapter retains its operator-supplied path-resolution
// contract. Only the new public `run` entry requires an absolute program path.
// The start observer receives the actual spawned child ID; it is not evidence
// of permissions, durable attempts or successful processing.
pub(crate) async fn run_owned(
    executable: &Path,
    arguments: &[OsString],
    limits: Limits,
    cancellation: &Cancellation,
    mut on_line: impl FnMut(&[u8]),
    on_start: impl FnOnce(u32),
) -> Result<Output, Failure> {
    let fail = |kind, detail| Failure {
        kind,
        stderr: Vec::new(),
        detail,
    };
    let maximum = match limits.stdout {
        Stdout::Capture { maximum_bytes } => maximum_bytes,
        Stdout::Lines {
            maximum_pending_bytes,
        } => maximum_pending_bytes,
    };
    let stderr_maximum = match limits.stderr {
        Stderr::Capture { maximum_bytes } | Stderr::Tail { maximum_bytes } => maximum_bytes,
    };
    if executable.as_os_str().is_empty()
        || limits.timeout.is_zero()
        || maximum == 0
        || stderr_maximum == 0
    {
        return Err(fail(FailureKind::Configuration, None));
    }
    if cancellation.is_cancelled() {
        return Err(fail(FailureKind::Cancelled, None));
    }
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let child = command
        .spawn()
        .map_err(|error| fail(FailureKind::Start, Some(error.to_string())))?;
    let mut owned = OwnedChild {
        group: child.id(),
        child,
    };
    on_start(owned.group.expect("newly spawned child ID"));
    let mut stdout = owned.child.stdout.take().expect("piped stdout");
    let mut stderr = owned.child.stderr.take().expect("piped stderr");
    let mut out = Vec::new();
    let mut pending = Vec::new();
    let mut tail = VecDeque::new();
    let mut out_closed = false;
    let mut err_closed = false;
    let mut stderr_limited = false;
    let mut failure = None;
    let mut detail = None;
    let mut timed_out = false;
    let mut stopping = false;
    let mut forced = false;
    let deadline = Instant::now() + limits.timeout;
    let mut stop_deadline = deadline;
    let mut out_chunk = [0_u8; 8192];
    let mut err_chunk = [0_u8; 8192];
    loop {
        enum Event {
            Cancel,
            Timeout,
            Force,
            Out(std::io::Result<usize>),
            Err(std::io::Result<usize>),
            Status(std::io::Result<std::process::ExitStatus>),
        }
        let event = tokio::select! {
            _ = cancellation.cancelled(), if !stopping => Event::Cancel,
            _ = tokio::time::sleep_until(deadline), if !stopping => Event::Timeout,
            _ = tokio::time::sleep_until(stop_deadline), if stopping && !forced => Event::Force,
            read = stdout.read(&mut out_chunk), if !out_closed => Event::Out(read),
            read = stderr.read(&mut err_chunk), if !err_closed => Event::Err(read),
            status = owned.child.wait(), if out_closed && err_closed => Event::Status(status),
        };
        match event {
            Event::Cancel => {}
            Event::Timeout => timed_out = true,
            Event::Force => {
                owned.signal(true);
                forced = true;
                continue;
            }
            Event::Out(Ok(0)) => out_closed = true,
            Event::Err(Ok(0)) => err_closed = true,
            Event::Out(Ok(read)) => {
                if failure.is_none() {
                    match limits.stdout {
                        Stdout::Capture { maximum_bytes } => {
                            if out.len().saturating_add(read) > maximum_bytes {
                                failure = Some(FailureKind::CaptureLimit);
                                out.clear();
                            } else {
                                out.extend_from_slice(&out_chunk[..read]);
                            }
                        }
                        Stdout::Lines {
                            maximum_pending_bytes,
                        } => {
                            for fragment in out_chunk[..read].split_inclusive(|b| *b == b'\n') {
                                if pending.len().saturating_add(fragment.len())
                                    > maximum_pending_bytes
                                {
                                    failure = Some(FailureKind::ProgressLimit);
                                    pending.clear();
                                    break;
                                }
                                pending.extend_from_slice(fragment);
                                if pending.last() == Some(&b'\n') {
                                    on_line(&pending[..pending.len() - 1]);
                                    pending.clear();
                                }
                            }
                        }
                    }
                }
            }
            Event::Err(Ok(read)) => {
                let chunk = &err_chunk[..read];
                match limits.stderr {
                    Stderr::Tail { maximum_bytes } => {
                        let keep = chunk.len().min(maximum_bytes);
                        let retained = tail
                            .len()
                            .saturating_add(keep)
                            .saturating_sub(maximum_bytes);
                        tail.drain(..retained);
                        tail.extend(&chunk[chunk.len() - keep..]);
                    }
                    Stderr::Capture { maximum_bytes } if !stderr_limited => {
                        let available = maximum_bytes - tail.len();
                        tail.extend(&chunk[..read.min(available)]);
                        if read > available {
                            stderr_limited = true;
                            failure.get_or_insert(FailureKind::StderrLimit);
                        }
                    }
                    Stderr::Capture { .. } => {}
                }
            }
            Event::Out(Err(error)) => {
                failure.get_or_insert(FailureKind::Io);
                detail = Some(error.to_string());
                out_closed = true;
            }
            Event::Err(Err(error)) => {
                failure.get_or_insert(FailureKind::Io);
                detail = Some(error.to_string());
                err_closed = true;
            }
            Event::Status(status) => {
                if status.is_ok() {
                    owned.group = None;
                } // reaped, no suspension before disarming
                let stderr = tail.into_iter().collect();
                let kind = failure
                    .or_else(|| {
                        cancellation
                            .is_cancelled()
                            .then_some(FailureKind::Cancelled)
                    })
                    .or_else(|| timed_out.then_some(FailureKind::TimedOut));
                if let Some(kind) = kind {
                    return Err(Failure {
                        kind,
                        stderr,
                        detail,
                    });
                }
                return match status {
                    Ok(status) if status.success() => Ok(Output {
                        stdout: out,
                        stderr,
                    }),
                    Ok(status) => Err(Failure {
                        kind: FailureKind::Exit {
                            code: status.code(),
                        },
                        stderr,
                        detail,
                    }),
                    Err(error) => Err(Failure {
                        kind: FailureKind::Wait,
                        stderr,
                        detail: Some(error.to_string()),
                    }),
                };
            }
        }
        if !stopping && (failure.is_some() || cancellation.is_cancelled() || timed_out) {
            stopping = true;
            stop_deadline = Instant::now() + limits.terminate_grace;
            owned.signal(false);
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
