# Original upload maintenance

This crate recovers existing private source uploads. It has no network client,
deployment entry point or storage credentials. A host supplies the same
repository, physical storage and accounting authorities that issued the upload.
Construct `Scope` from trusted host configuration and the current Creator home.

## Host integration

Call `repair_turn` with a complete, generation-checked journal and settlement
inventory. The durable repair cursor rotates over the original journal IDs,
including after a failed item. Cursor position has no bearing on authorization.
An unexpired prepared upload waits for issuance. Expired sessions and interrupted
closures resume from the committed journal. A recovered version must be recorded
even when its saved actor can no longer complete the logical source.

Call `run_cleanup` with a bounded limit and a UTC millisecond clock. The queue
comes from current cancellation records. Each checkpoint compares the previous
source and appends its system audit in the same transaction. A failed purge uses
a fixed retry message. A successful attempt also schedules a later inspection
because an already issued capability may complete late.

Use `Session::retain` or `Session::close_with` to derive a physical write.
Commit its journal value and pending settlement record together, preserving
the assigned data home. Existing records must match the derived intent.
A host can use `Session::durable_intent` to check that record and mark it
acknowledged only after its own ledger confirms the same operation. Retaining
a physical receipt does not make the source ready for publication.

The host must enforce the following invariants.

* Bind each read and conditional write to the same instance, tenant, Creator,
  cell, region and current repository generation. Verify durable outbox records
  and their full inputs before acknowledging settlement.
* Report an outstanding delivery only as `AccountingPending` after verifying
  the exact durable intent. Recovery can then return `usage_pending`. Cleanup
  still requires a confirmed positive settlement before it can remove bytes.
* Check `Removal::verify_scope` against the trusted storage binding. Tenant
  identity is part of the grant even though it is absent from the wire request.
* Keep provider calls outside the metadata transaction. Fence outstanding
  uploads before release. If storage observed a completed version during
  closure, journal the version and its positive usage together.
* Recheck current actor, source, quota and safety policy before making a source
  ready. Maintenance authority alone permits only physical settlement, recovery
  and the matching audit.
* Commit the exact cancelled source and immutable target before removal.
  Reconcile a lost response against the saved version and retain the permanent
  upload fence. An absence proof precedes the negative usage entry. Settlement
  must deduplicate on the original usage key and immutable proof.
* Treat a missing or malformed receipt as unresolved. Never delete an object
  from a submitted key, infer removed bytes from cancellation, or log the
  provider record. It may contain temporary capabilities.

Both local durable seals and distinct empty current-version fences are
supported. The Rust reader rejects malformed or contradictory evidence,
including a null version ID or an invalid saved seal, before invoking an adapter.
Records without a journal require reconciliation by their original storage
owner. The public API does not synthesize upload sessions for legacy files.

## Finalizing a retained file

After committing a receipt and its usage intent, reload the journal and call
`finalization::finalize`. Implement `finalization::Host` with three operations.

1. `observe` must reauthorize the **saved actor** against the current Creator
   and source. Supply actual guarded records, never access claims from a job.
   Check current reservation admission. If it has expired, only accept an
   exact acknowledged usage intent and an independent current policy grant.
2. `prepare` must verify the private immutable object bytes, complete required
   processing and preserve previous metadata. Keep this outside transactions.
   The crate reopens authority after preparation. Pending cancellation or
   loss of authority leaves the receipt and its accounting intact.
3. `accept` must guard every dependency from the second observation and the
   exact journal. Commit the source revision, audit and completed journal in
   one transaction. A timeout does not authorize replay. Reload state and
   reconcile any side effects before preparing again.

This API is additive. No persisted format or worker schedule changes.

## Local checks

Run from the repository root after the locked workspace build.

```sh
cargo test --locked --manifest-path rust/packages/source-uploads/Cargo.toml
cargo clippy --locked --all-targets --manifest-path rust/packages/source-uploads/Cargo.toml -- -D warnings
node scripts/verify-source-upload-maintenance-rust.mjs
node scripts/verify-source-file-finalization-rust.mjs
```

The comparison uses the existing runtime to select repairs, derive cleanup
records, and check journal and removal facts. It substitutes local effects
at the repair boundary. Rust tests inject failures around storage and
accounting acknowledgments. Each real host must separately qualify its
transactions, adapters and entry points before replacing a worker.
