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
