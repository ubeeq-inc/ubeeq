# Private original uploads

This crate admits, cancels and recovers private source uploads. It has no network client,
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

## Reclaiming a generated asset

Use `OwnedAssetVersion::bind(scope, expected_key, request)` for a completed
private derivative. Build the existing `OwnedVersionRemovalRequest` from
the saved upload and object receipts. Derive the expected key separately
from the trusted home, Creator and asset generation. Original upload keys
remain reserved for the session cancellation protocol.

The host checks authority, closes positive usage and excludes references
before committing an immutable intent that prevents reuse. Rebuild the
binding from the same journal on retry. Validate the returned proof with
`absence` and persist it before posting a single, idempotent usage adjustment.
Keep the intent pending on a storage error. A matching fingerprint alone
does not establish that any bytes were removed. Never expose the receipt,
request or fence to an untrusted client.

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

## Private upload admission

Use `admission::initiate` once a pending source record is committed.
`Actor` must contain a host-authenticated subject and the bound Creator,
tenant, cell, region and bucket. Never use a request body for host authority.
The host implements `admission::Host` over the same durable repository and
physical adapters as recovery.

- Observe a coherent Creator, file, access and upload journal. Bind its
  guard to the caller, home assignment, role, active membership, source
  revision and journal value or absence. Enforce product-specific holds
  and account status on every observation.
- Persist the immutable request before reserving storage. Reserve by the
  original journal key. A reservation can be retried only under exactly
  the same request. A known quota refusal closes the upload. An uncertain
  result stays recoverable.
- Generate a capability for the same private request only. The host must
  enforce the exact key, checksum, byte count, expiry, conditional write
  and idempotency key. A capability lasts at most 15 minutes.
- Compare the current admission and authority conditions when saving a
  capability and again before exposing it. Return `false` from `commit`
  only for an unambiguous conditional conflict. Use `Error::Uncertain`
  for an unknown commit result. Do not deliver or log pending capabilities.
  Return successful capabilities only to the initiating actor in a private,
  non-cacheable response. A completed replay cannot authorize a new upload.
- `admission::cancel` requires current source editing authority and the
  observed revision. The host commits the cancellation and append-only
  audit together before physical sealing. Never release reserved bytes
  solely because a cancellation succeeded. A late winning object is retained
  for accounting and the existing removal procedure. After sealing, confirm
  the caller still has access to the same file and journal before returning
  its receipt. Use `Issued::into_value` and `Outcome::into_value` for the
  client response. Never serialize the journal or quota guard as a reply.

`Failure::Refused` carries a command status and stable reason code.
Quota ports must supply a safe code without user data. Route repository
failures through the host's existing error handling. Admission and cancellation
do not grant publication or download permission.

Run `node scripts/verify-source-upload-admission-rust.mjs` after building the
runtime. It compares the existing service against the Rust commands and
exercises failures at the Rust transaction boundary with synthetic records.
Consumers must pin a reviewed revision and qualify their actual repository,
quota and provider bindings separately. Existing upload records, request
hashes and recovery interfaces are unchanged.

## Completing an issued upload

`completion::complete` accepts only the initiating actor from the host. In
addition to the admission adapter, implement `completion::Host`. A new
command first checks the current file, actor, home and journal. For stricter
recovery, the host also requires current policy before any provider action.

- Resolve an unknown physical result by recovery before submitting and again
  on a failed acknowledgement. Use the exact immutable receipt. Never submit
  a second provider completion inside one command.
- Record the positive storage fact and intent even on an admission hold.
  Use the source finalizer for the separate logical transition. Return
  `Attempt::Retired` if a prepared output lost its writer. An observation
  cannot restart decoding, deliver usage or retry the remote write.
- Include source, journal, completion audit and exact usage intent in one
  guarded read before returning the result. A ready source requires the
  initiating actor's matching version and audit. An outstanding settlement
  remains visible as `usagePending`. Recheck policy on stricter retries and
  after a read collision. Do not grant access to an original on this basis.
- For a possible competing completion, verify the version again at storage
  and confirm current policy, reservation when pending, and source access.
  The retired writer observes for up to five seconds and 201 reads. An
  already started read may finish. Implement `wait` with an asynchronous
  timer, and keep provider and timer awaits outside transactions.

The admission comparison also exercises completion, including a lost
provider acknowledgement, denied finalization, a changed receipt,
a successor writer, proof conflicts and revocation. All storage is synthetic.
No server is bound automatically by this crate.
