use super::*;
fn limits() -> Limits {
    Limits {
        timeout: Duration::from_secs(5),
        terminate_grace: Duration::from_millis(25),
        stderr: Stderr::Tail { maximum_bytes: 16 },
        stdout: Stdout::Capture {
            maximum_bytes: 1024 * 1024,
        },
    }
}
fn arguments(script: &str) -> Vec<OsString> {
    vec!["-c".into(), script.into()]
}
fn lines() -> Limits {
    Limits {
        stdout: Stdout::Lines {
            maximum_pending_bytes: 65536,
        },
        ..limits()
    }
}
async fn gone(pid: u32) -> bool {
    for _ in 0..200 {
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && stat
                .rsplit_once(") ")
                .is_some_and(|(_, tail)| tail.starts_with('Z'))
        {
            return true;
        }
        if !Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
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
fn pid(line: &[u8], prefix: &[u8]) -> Option<u32> {
    line.strip_prefix(prefix)
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.parse().ok())
}

#[tokio::test]
async fn concurrent_pipes_have_independent_capture_and_tail_bounds() {
    let output = run(
        Path::new("/bin/sh"),
        &arguments(
            "head -c 600000 /dev/zero & head -c 600000 /dev/zero >&2 & wait; printf SUFFIX >&2",
        ),
        limits(),
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(output.stdout, vec![0; 600000]);
    assert_eq!(output.stderr, [vec![0; 10], b"SUFFIX".to_vec()].concat());
}
#[tokio::test]
async fn captured_bytes_preserve_utf8_boundaries_and_non_utf8_exactly() {
    let output = run(
        Path::new("/bin/sh"),
        &arguments(r"printf '\377\000\303'; sleep 0.02; printf '\251'"),
        limits(),
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(output.stdout, vec![255, 0, 195, 169]);
}
#[tokio::test]
async fn complete_progress_lines_cross_reads_and_leave_trailing_partial_unemitted() {
    let mut received = Vec::new();
    let output = run(
        Path::new("/bin/sh"),
        &arguments("printf 'frame=1\nout_'; sleep 0.02; printf 'time_us=9\nprogress=end\npartial'"),
        lines(),
        &Cancellation::default(),
        |line| received.push(line.to_vec()),
    )
    .await
    .unwrap();
    assert!(output.stdout.is_empty());
    assert_eq!(
        received,
        vec![
            b"frame=1".to_vec(),
            b"out_time_us=9".to_vec(),
            b"progress=end".to_vec()
        ]
    );
}
#[tokio::test]
async fn a_batch_of_short_lines_does_not_consume_the_unfinished_line_budget() {
    let mut received = Vec::new();
    run(
        Path::new("/bin/sh"),
        &arguments("printf 'a\nb\nc\nd\ne\n'"),
        Limits {
            stdout: Stdout::Lines {
                maximum_pending_bytes: 2,
            },
            ..limits()
        },
        &Cancellation::default(),
        |line| received.push(line.to_vec()),
    )
    .await
    .unwrap();
    assert_eq!(received.len(), 5);
}
#[tokio::test]
async fn capture_overflow_stops_the_actual_child_without_success() {
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        run(
            Path::new("/bin/sh"),
            &arguments("head -c 2048 /dev/zero; sleep 60"),
            Limits {
                stdout: Stdout::Capture {
                    maximum_bytes: 1024,
                },
                ..limits()
            },
            &Cancellation::default(),
            |_| {},
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::CaptureLimit);
    assert!(result.stderr.len() <= 16);
}

#[tokio::test]
async fn stderr_capture_overflow_preserves_the_prefix_and_stops_the_child() {
    let result = run(
        Path::new("/bin/sh"),
        &arguments("head -c 2048 /dev/zero >&2; sleep 60"),
        Limits {
            stderr: Stderr::Capture {
                maximum_bytes: 1024,
            },
            ..limits()
        },
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::StderrLimit);
    assert_eq!(result.stderr, vec![0; 1024]);
}

#[tokio::test]
async fn complete_line_boundaries_include_the_delimiter() {
    for (line, accepted) in [("1234567", true), ("12345678", false)] {
        let mut received = 0;
        let result = run(
            Path::new("/bin/sh"),
            &arguments(&format!("printf '{line}\\n'")),
            Limits {
                stdout: Stdout::Lines {
                    maximum_pending_bytes: 8,
                },
                ..limits()
            },
            &Cancellation::default(),
            |_| received += 1,
        )
        .await;
        assert_eq!(result.is_ok(), accepted);
        assert_eq!(received, usize::from(accepted));
        if !accepted {
            assert_eq!(result.unwrap_err().kind, FailureKind::ProgressLimit);
        }
    }
}
#[tokio::test]
async fn an_unterminated_progress_line_is_bounded_and_never_reported() {
    let mut received = 0;
    let result = run(
        Path::new("/bin/sh"),
        &arguments("head -c 33 /dev/zero; sleep 60"),
        Limits {
            stdout: Stdout::Lines {
                maximum_pending_bytes: 32,
            },
            ..limits()
        },
        &Cancellation::default(),
        |_| received += 1,
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::ProgressLimit);
    assert_eq!(received, 0);
}
#[tokio::test]
async fn pre_cancelled_operations_never_try_to_start_a_program() {
    let control = Cancellation::default();
    control.cancel();
    let directory = tempfile::tempdir().unwrap();
    let result = run(
        &directory.path().join("missing"),
        &[],
        limits(),
        &control,
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::Cancelled);
    assert!(result.detail.is_none());
}
#[tokio::test]
async fn cancellation_terminates_and_reaps_the_actual_owned_child() {
    let control = Cancellation::default();
    let mut child = None;
    let result = run(
        Path::new("/bin/sh"),
        &arguments("printf 'pid=%s\n' \"$$\"; exec sleep 60"),
        lines(),
        &control,
        |line| {
            child = pid(line, b"pid=");
            control.cancel();
        },
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::Cancelled);
    assert!(gone(child.unwrap()).await);
}
#[tokio::test]
async fn ignored_termination_is_followed_by_force_after_the_grace() {
    let control = Cancellation::default();
    let mut child = None;
    let start = Instant::now();
    let result = run(
        Path::new("/bin/sh"),
        &arguments("trap '' TERM; printf 'pid=%s\n' \"$$\"; while :; do sleep 1; done"),
        lines(),
        &control,
        |line| {
            child = pid(line, b"pid=");
            control.cancel();
        },
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::Cancelled);
    assert!(start.elapsed() >= limits().terminate_grace);
    assert!(gone(child.unwrap()).await);
}
#[tokio::test]
async fn a_process_with_closed_pipes_still_has_an_execution_deadline() {
    let result = run(
        Path::new("/bin/sh"),
        &arguments("exec 1>&- 2>&-; sleep 60"),
        Limits {
            timeout: Duration::from_millis(100),
            ..limits()
        },
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::TimedOut);
}
#[tokio::test]
async fn exited_leader_does_not_leave_an_ignored_descendant_and_open_pipe() {
    let mut descendant = None;
    let result = run(
        Path::new("/bin/sh"),
        &arguments("(trap '' TERM; exec sleep 60) & printf 'child=%s\n' \"$!\"; exit 0"),
        Limits {
            timeout: Duration::from_millis(200),
            ..lines()
        },
        &Cancellation::default(),
        |line| descendant = pid(line, b"child="),
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::TimedOut);
    assert!(gone(descendant.unwrap()).await);
}
#[tokio::test]
async fn dropping_a_waiter_kills_the_actual_process() {
    let (sender, ready) = tokio::sync::oneshot::channel();
    let mut sender = Some(sender);
    let control = Cancellation::default();
    let args = arguments("printf 'pid=%s\n' \"$$\"; exec sleep 60");
    let mut operation = Box::pin(run(
        Path::new("/bin/sh"),
        &args,
        lines(),
        &control,
        |line| {
            if let Some(id) = pid(line, b"pid=") {
                let _ = sender.take().unwrap().send(id);
            }
        },
    ));
    let actual = tokio::select! { _=&mut operation=>panic!("child must stay active until its owner drops"), actual=ready=>actual.unwrap() };
    drop(operation);
    assert!(gone(actual).await);
}
#[tokio::test]
async fn abnormal_exit_retains_the_observed_code_and_stderr_tail() {
    let result = run(
        Path::new("/bin/sh"),
        &arguments("printf 'prefix diagnostic-tail' >&2; exit 7"),
        limits(),
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::Exit { code: Some(7) });
    assert_eq!(result.stderr, b" diagnostic-tail");
}
#[tokio::test]
async fn relative_paths_and_unbounded_limits_fail_before_start() {
    for (path, configuration) in [
        (Path::new("sh"), limits()),
        (
            Path::new("/bin/sh"),
            Limits {
                timeout: Duration::ZERO,
                ..limits()
            },
        ),
        (
            Path::new("/bin/sh"),
            Limits {
                stdout: Stdout::Capture { maximum_bytes: 0 },
                ..limits()
            },
        ),
        (
            Path::new("/bin/sh"),
            Limits {
                stderr: Stderr::Tail { maximum_bytes: 0 },
                ..limits()
            },
        ),
    ] {
        let result = run(path, &[], configuration, &Cancellation::default(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(result.kind, FailureKind::Configuration);
    }
}
#[tokio::test]
async fn a_missing_executable_reports_start_failure_without_an_exit_claim() {
    let directory = tempfile::tempdir().unwrap();
    let result = run(
        &directory.path().join("missing"),
        &[],
        limits(),
        &Cancellation::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(result.kind, FailureKind::Start);
    assert!(result.detail.is_some());
    assert!(result.stderr.is_empty());
}

#[tokio::test]
async fn a_panicking_progress_consumer_cannot_leave_the_owned_child_running() {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };
    let child = Arc::new(AtomicU32::new(0));
    let observed = child.clone();
    let task = tokio::spawn(async move {
        run(
            Path::new("/bin/sh"),
            &arguments("printf 'pid=%s\n' \"$$\"; exec sleep 60"),
            lines(),
            &Cancellation::default(),
            |line| {
                observed.store(pid(line, b"pid=").unwrap(), Ordering::Release);
                panic!("test-only progress consumer failure");
            },
        )
        .await
    });
    assert!(task.await.unwrap_err().is_panic());
    assert!(gone(child.load(Ordering::Acquire)).await);
}

#[tokio::test]
async fn cloned_control_cancels_all_owned_processes_and_each_is_drained() {
    let control = Cancellation::default();
    let mut tasks = Vec::new();
    let mut ready = Vec::new();
    for _ in 0..3 {
        let peer = control.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        ready.push(receiver);
        tasks.push(tokio::spawn(async move {
            let mut sender = Some(sender);
            run(
                Path::new("/bin/sh"),
                &arguments("printf 'pid=%s\n' \"$$\"; exec sleep 60"),
                lines(),
                &peer,
                |line| {
                    let _ = sender.take().unwrap().send(pid(line, b"pid=").unwrap());
                },
            )
            .await
        }));
    }
    let mut pids = Vec::new();
    for receiver in ready {
        pids.push(receiver.await.unwrap());
    }
    control.cancel();
    for task in tasks {
        assert_eq!(
            task.await.unwrap().unwrap_err().kind,
            FailureKind::Cancelled
        );
    }
    for pid in pids {
        assert!(gone(pid).await);
    }
}
