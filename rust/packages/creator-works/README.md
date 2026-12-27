# Creator Work commands

This private Cargo crate implements the read and write decisions of
`CreatorWorkService` in the public core package. It has no backend, identity
service or network dependency. A Work remains an open JSON record so
unknown application fields survive round trips.

## Host contract

Resolve the actor, tenant, active cell and Creator first. Authorize the
specific request and construct a `Scope` on the server. Supply a complete,
consistent snapshot including deleted Works to `Scope::inventory`. Rows for
other Creators or tenants are excluded. Duplicate scoped Work IDs fail
closed. A get can retrieve a tombstone. A list excludes tombstones by
default when `include_deleted` is false, filters a title, description or
single tag by substring, and preserves the input order.

For creation, pass a validated full Work with the assigned ID and timestamps.
The proposal starts at draft revision one. For revision, load the original,
apply the permitted fields to a copy and pass the complete result with the
host time. Never forward an arbitrary client record as the proposed edit.
The service owns identity, creation time, revision, alias history and status
timestamps. The host owns editable field rules, history checks, lifecycle
policy and effects on other records.

A proposal is an uncommitted decision. Atomically require all of the following
when accepting it.

- Recheck authorization, home cell, snapshot generation and any other inputs
  to the decision. Bind a request identity to the actor, operation, scope
  and canonical input. Record the result and audit once.
- Require an absent Work for `expected_revision: None`. Otherwise compare
  the stored revision to the proposed precondition. A failed comparison
  cannot become an upsert.
- Reserve the live slug and aliases against the current Creator inventory.
  Deleted Works release their names. A restore must reclaim all prior names,
  including those missing from the submitted edit. Reject a conflicting
  restore or rename without changing the original row.

Reuse the existing result only after rechecking current authorization.
An invalid record or missing snapshot is a reconciliation failure. No
operation here removes bytes, history, delivery receipts or remote content.

## Local checks

Run `cargo test --locked --manifest-path rust/packages/creator-works/Cargo.toml`
and build the core workspace. Run `node scripts/verify-creator-works-rust-parity.mjs`
to compare results, denial codes and conditional writes against the
TypeScript service. The Rust tests additionally cover ambiguous records,
invalid revisions and an attempted overwrite of a deleted ID.

`content_availability` classifies an already authorized Work and its
assets using the public core's source quality rules. It does not
resolve delivery URLs or authorize access.

## Asset attachment

Use `Inventory::attach` with an authorized, consistently read Work, all
its current and superseded joined assets, and a fresh asset ID. Supply a
storage predicate that verifies the immutable object against the chosen
asset. The default append preserves the existing primary and takes the
next position after the largest previous position. A reviewed
`attachments::Replacement` supplies the previous ID and checksum and
the expected Work revision. It retains the old asset and marks only the
matching Work link as superseded. Existing positions, link fields and
unrelated Work fields survive replacement.

The caller owns per-asset permissions, storage policy and replay
receipts. Commit the proposed Work, fresh asset, new attachment and
optional superseded link together. Recheck Creator authority, cell,
Work revision, asset absence, previous object identity and link state
inside that transaction. A proposal does not delete storage, authorize
public delivery, or indicate that any external operation succeeded.

Run `node scripts/verify-creator-works-rust-parity.mjs` after building
the core package to compare append behavior and conditional commit
inputs with `CreatorAssetService`. Replacement, isolation, corruption
and numeric boundaries are exercised in `tests/attachments.rs`.
