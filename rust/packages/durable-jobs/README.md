# Durable jobs

The original JSON durable-job queue protocol: stable cell-scoped identifiers,
revisioned records, enqueue replay, current leases, retry budgets, dead lettering,
cancellation, explicit recovery, paged filtering and original request
traces. A lease ownership marker never replaces the published request trace.

The host supplies a real `Store`, notification port, ISO observation clock and
fresh token generator. Notifications are wakeups only. A failed notification
leaves the committed job intact; replay returns that same record, and periodic
queue polling must still operate. The original eventually consistent index
selects candidates; the accepting current-record condition decides lease ownership.
Index lists are not authoritative Creator, publication or deletion inventories. Unknown accepting-write outcomes remain errors;
they never prove a job was absent, cancelled, acknowledged or completed.

Stores must preserve full original records and unknown fields, exact prior
revisions and each `Condition` at the accepting write. Claim conditions include
cell, state and original due time; completion/retry conditions include current
owner and unexpired lease. This package is not an in-memory durable service.

`capture_lease` produces a non-serializable observation tied to the exact store.
The adapter must enlist it in the same accepting transaction as host effects,
propagate failures to that transaction and reject a foreign store. It is not
Creator/actor/source authority or a complete Native-authoring accepting scope.
The configured host must independently qualify those checks and lifetime rules.

## Core worker dispatch

Create one `worker::Dispatcher` per configured cell with the enabled
`Consumers`. Call `run` with the durable queue, that cell's `Host` and
the trusted worker identity. The dispatcher alternates content preparation
and Core polling. It preserves the first error if neither poll finds work.
Only the polling order is local to the process.

The host owns upload and output repair, terminal usage recovery and draining,
commerce, policy scans, deployment outbox recovery, preparation and asset
processing. A consumer should return `None` for an idle queue. Supply
the current cell's durable audit writer for deferred operations.

Website deployment precedes building. Both use a 120-second lease. The host
must verify the workspace, policy, intent and target against authoritative
records and enlist the observed lease when accepting writes. Resume the same
attempt across retries. Busy, unknown and verifying attempts wait 30 seconds
for reconciliation. Execution failures use the queue's retry budget, with
a 30-second delay for deployment and one second for builds. Completion of a
queue item alone provides no evidence that a website is serving.

## Completed upload recovery

Use `upload::Pending::inspect` on a completed, pending `runtime-upload`
record and its original private asset. Supply the trusted instance, cell
and region. The planner checks the original request digest, object path,
version, checksum, size, type, ownership and optional reservation. It
does not establish current Work access, reserve quota or contact storage.

Read the exact queue record at `Pending::job_id()`. Call `plan` with that
record or confirmed absence and the host's current UTC timestamp in
millisecond ISO format. Preserve a matching job in any queue state, including
leased and terminal jobs. A fresh job requires a pending asset. If the asset
has changed versions, reconcile the previous upload before scheduling any
replacement. A mismatched job, an inconsistent claim or an uncertain read
must never be treated as absence.

Commit the next upload record and any new job in one transaction. Check
the original upload revision and value, asset, current authority and
either the exact observed job or its absence in that transaction. Keep
all prior usage and storage evidence. Send `Handoff::notification()` only
after commit. On a lost acknowledgment re-read the upload and durable job.
A lost wakeup is recoverable through normal polling. The original record
identity, job ID, payload, trace and retry budget remain compatible.

Run `cargo test --locked --manifest-path rust/packages/durable-jobs/Cargo.toml`
for the planner and queue contract checks. The AWS jobs adapter has a
separate local dispatch test for the underlying queue.

## Expired private uploads with storage reservations

The `upload::recovery` planner uses the same trusted scope and original
record formats. Use a canonical UTC timestamp and verify the current
Creator and home routing at every commit. A malformed record, a failed
read or an ambiguous storage result requires reconciliation.

1. Persist the update from `begin` under an exact condition on the original
   upload before contacting storage. Resume a saved closing row with
   `Closing::read`. An unexpired reservation stays open.
2. If the upload has no provider, `seal(None, at)` derives the original
   never-issued proof. Otherwise check that the saved capability refers to
   the exact private object in the configured storage account. Ask that
   adapter for a terminal observation. A missing object alone cannot
   establish that a late write is impossible.
3. For a verified seal, commit the upload and closure intent atomically.
   Validate the linked records with `pending_closure`, send the original
   request to the idempotent quota authority and conditionally mark the
   intent closed. A lost response must replay the same request.
4. For a completed object, pass the original observation and current Work
   to `recover`. Save completion facts if requested and read back the
   closing row. Commit all records returned by the next call in one
   transaction. Guard the upload, owner and Work, including absence.
   Require the new records to be absent. On a conflict re-read the records.
5. Deliver the usage intent with the physical write time and original
   reservation key. A missing or deleted Work or a conflicting completion
   keeps the bytes private and accounted for without creating a processing
   job. Only a completed upload with its pending asset can proceed to the
   processing handoff above.

The planner cannot confer authority, verify a provider response or
perform a write. Host adapters must test these steps under contention
and after lost acknowledgments before enabling recovery.
