use crate::records::AttemptOutboxLease;
use ubeeq_integration_contracts::{
    IntegrationError, IsoTimestamp, JobState, ReceiptDisposition, RemoteState, RequestId,
    StepOutcome,
};

/// Returns whether a direct control/claim state transition `(from -> to)` is legal via `transition_job_state`.
///
/// Critically:
/// - `(Running, Queued)` is ALWAYS illegal here so no control-plane path (`retry_job`) can re-queue a `Running` job.
///   Worker step checkpointing (`ContinueWithCheckpoint`) uses `apply_step_outcome` for `Running -> Queued`.
/// - `Uncertain` NEVER transitions directly to `Queued`, `RetryWait`, or `Running` via generic retry;
///   it leaves `Uncertain` strictly through `apply_reconcile_outcome`.
pub const fn is_legal_transition(from: JobState, to: JobState) -> bool {
    use JobState::*;
    match (from, to) {
        (Prepared, AwaitingApproval | Scheduled | Queued | Cancelled | Failed) => true,
        (AwaitingApproval, Scheduled | Queued | Cancelled | Failed) => true,
        (Scheduled, Queued | Cancelled | RequiresAction | Uncertain | Verifying | Failed) => true,
        (Queued, Running | Cancelled | RequiresAction | Uncertain | Verifying | Failed) => true,
        (
            Running,
            Verifying | Succeeded | HandedOff | RetryWait | RequiresAction | Uncertain
            | CancelRequested | Cancelled | Failed,
        ) => true,
        (Verifying, Succeeded | HandedOff | RetryWait | Uncertain | RequiresAction | Failed) => {
            true
        }
        (
            RetryWait,
            Running | Queued | Cancelled | RequiresAction | Uncertain | Verifying | Failed,
        ) => true,
        (RequiresAction, Queued | Cancelled | Uncertain | Verifying | Failed) => true,
        (CancelRequested, Cancelled | Succeeded | HandedOff | Verifying | Uncertain | Failed) => {
            true
        }
        // Uncertain transitions are exclusively performed by `apply_reconcile_outcome`.
        _ => false,
    }
}

pub fn transition_job_state(
    job: &mut AttemptOutboxLease,
    to: JobState,
    now: IsoTimestamp,
    request_id: &RequestId,
) -> Result<(), IntegrationError> {
    if !is_legal_transition(job.state, to) {
        let code = if job.state == JobState::Uncertain {
            "UNCERTAIN_REQUIRES_RECONCILE"
        } else {
            "INVALID_STATE_TRANSITION"
        };
        return Err(IntegrationError::conflict(
            code,
            format!(
                "Illegal job transition from '{}' to '{}'",
                job.state.as_str(),
                to.as_str()
            ),
            request_id.clone(),
            if job.state == JobState::Uncertain {
                Some("reconcile".to_string())
            } else {
                None
            },
        ));
    }
    job.state = to;
    job.updated_at = now;
    Ok(())
}

pub fn compute_retry_backoff_seconds(
    attempt: u32,
    retry_after_hint: Option<u64>,
    base_seconds: u64,
    max_seconds: u64,
) -> u64 {
    let shift = attempt.saturating_sub(1).min(10);
    let exp = base_seconds.saturating_mul(1u64 << shift).min(max_seconds);
    retry_after_hint.unwrap_or(0).max(exp).min(max_seconds)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeTransitionResult {
    pub new_state: JobState,
    pub new_remote_state: RemoteState,
    pub next_due_after_seconds: Option<u64>,
    pub clear_unreconciled_attempt: bool,
}

/// Maps an adapter `StepOutcome` during `Running` (or `CancelRequested`) execution to the
/// next `JobState` and `RemoteState`.
///
/// Note: `ContinueWithCheckpoint` transitions `Running -> Queued` and sets
/// `clear_unreconciled_attempt: true` when `!cancel_requested`, because the step completed
/// cleanly at an explicit checkpoint (next tick will persist a fresh idempotency key and
/// `has_unreconciled_submission_attempt = true` before invoking `execute_step`).
pub fn apply_step_outcome(
    job: &AttemptOutboxLease,
    outcome: &StepOutcome,
) -> OutcomeTransitionResult {
    match outcome {
        StepOutcome::CompletedWithReceipt { receipt } => {
            let new_state = match receipt.disposition {
                ReceiptDisposition::HandedOff => JobState::HandedOff,
                ReceiptDisposition::Succeeded => {
                    if receipt.observed_remote_state == RemoteState::Processing {
                        JobState::Verifying
                    } else {
                        JobState::Succeeded
                    }
                }
            };
            OutcomeTransitionResult {
                new_state,
                new_remote_state: receipt.observed_remote_state,
                next_due_after_seconds: None,
                clear_unreconciled_attempt: true,
            }
        }
        StepOutcome::ContinueWithCheckpoint {
            next_due_after_seconds,
            ..
        } => {
            if job.cancel_requested || job.state == JobState::CancelRequested {
                OutcomeTransitionResult {
                    new_state: JobState::CancelRequested,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: None,
                    clear_unreconciled_attempt: false,
                }
            } else {
                OutcomeTransitionResult {
                    new_state: JobState::Queued,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: *next_due_after_seconds,
                    clear_unreconciled_attempt: true,
                }
            }
        }
        StepOutcome::RetryAfter {
            retry_after_seconds,
            ..
        } => {
            if job.cancel_requested || job.state == JobState::CancelRequested {
                OutcomeTransitionResult {
                    new_state: JobState::CancelRequested,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: Some(*retry_after_seconds),
                    clear_unreconciled_attempt: false,
                }
            } else if job.attempt >= job.max_attempts {
                OutcomeTransitionResult {
                    new_state: JobState::Failed,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: None,
                    clear_unreconciled_attempt: true,
                }
            } else {
                OutcomeTransitionResult {
                    new_state: JobState::RetryWait,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: Some(compute_retry_backoff_seconds(
                        job.attempt,
                        Some(*retry_after_seconds),
                        5,
                        3600,
                    )),
                    clear_unreconciled_attempt: true,
                }
            }
        }
        StepOutcome::ReconnectRequired { .. } | StepOutcome::PolicyBlocked { .. } => {
            if job.cancel_requested || job.state == JobState::CancelRequested {
                OutcomeTransitionResult {
                    new_state: JobState::CancelRequested,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: None,
                    clear_unreconciled_attempt: false,
                }
            } else {
                OutcomeTransitionResult {
                    new_state: JobState::RequiresAction,
                    new_remote_state: job.remote_state,
                    next_due_after_seconds: None,
                    clear_unreconciled_attempt: true,
                }
            }
        }
        StepOutcome::UncertainOutcome { .. } => OutcomeTransitionResult {
            new_state: JobState::Uncertain,
            new_remote_state: RemoteState::Unknown,
            next_due_after_seconds: None,
            clear_unreconciled_attempt: false,
        },
        StepOutcome::TerminalFailure {
            observed_remote_state,
            ..
        } => OutcomeTransitionResult {
            new_state: JobState::Failed,
            new_remote_state: observed_remote_state.unwrap_or(job.remote_state),
            next_due_after_seconds: None,
            clear_unreconciled_attempt: true,
        },
    }
}

/// Resolves `Uncertain`, `Verifying`, `CancelRequested`, or unreconciled/receipted `RequiresAction`
/// strictly from `reconcile_step`. Note that `Verifying` self-loop polling on `RetryAfter`,
/// `ContinueWithCheckpoint`, or `UncertainOutcome` is preserved by the caller.
pub fn apply_reconcile_outcome(
    was_cancel_requested: bool,
    outcome: &StepOutcome,
) -> OutcomeTransitionResult {
    match outcome {
        StepOutcome::CompletedWithReceipt { receipt } => {
            // Never hide an already-committed remote effect even if cancel was requested!
            let new_state = match receipt.disposition {
                ReceiptDisposition::HandedOff => JobState::HandedOff,
                ReceiptDisposition::Succeeded => {
                    if receipt.observed_remote_state == RemoteState::Processing {
                        JobState::Verifying
                    } else {
                        JobState::Succeeded
                    }
                }
            };
            OutcomeTransitionResult {
                new_state,
                new_remote_state: receipt.observed_remote_state,
                next_due_after_seconds: None,
                clear_unreconciled_attempt: true,
            }
        }
        StepOutcome::ContinueWithCheckpoint {
            next_due_after_seconds,
            ..
        } => OutcomeTransitionResult {
            new_state: JobState::Uncertain,
            new_remote_state: RemoteState::Unknown,
            next_due_after_seconds: *next_due_after_seconds,
            clear_unreconciled_attempt: false,
        },
        StepOutcome::TerminalFailure {
            observed_remote_state,
            ..
        } => OutcomeTransitionResult {
            new_state: if was_cancel_requested {
                JobState::Cancelled
            } else {
                JobState::Failed
            },
            new_remote_state: observed_remote_state.unwrap_or(RemoteState::Unknown),
            next_due_after_seconds: None,
            clear_unreconciled_attempt: true,
        },
        StepOutcome::RetryAfter {
            retry_after_seconds,
            ..
        } => OutcomeTransitionResult {
            new_state: JobState::Uncertain,
            new_remote_state: RemoteState::Unknown,
            next_due_after_seconds: Some(*retry_after_seconds),
            clear_unreconciled_attempt: false,
        },
        StepOutcome::UncertainOutcome { .. } => OutcomeTransitionResult {
            new_state: JobState::Uncertain,
            new_remote_state: RemoteState::Unknown,
            next_due_after_seconds: None,
            clear_unreconciled_attempt: false,
        },
        StepOutcome::ReconnectRequired { .. } | StepOutcome::PolicyBlocked { .. } => {
            OutcomeTransitionResult {
                new_state: JobState::RequiresAction,
                new_remote_state: RemoteState::Unknown,
                next_due_after_seconds: None,
                clear_unreconciled_attempt: false,
            }
        }
    }
}
