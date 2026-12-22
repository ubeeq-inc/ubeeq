# Collection metadata

This Rust library implements the field, graph and proposal rules in
`packages/core/src/collection-metadata.ts`. It works on a private JSON
snapshot with trusted ID and UTC clock ports. It has no storage, credential
or network access.

- Read the existing collection, metadata state and graph within one
  tenant, Creator and home cell. Check the caller and the actor recorded on
  each connection against current permissions. Supply adapter capabilities
  and fresh observations from trusted host code.
- `metadata_snapshot` and `plan_metadata` distinguish missing observations
  from explicit clears. A paused connection keeps its writer reservation.
  A stale baseline or unavailable automatic baseline requires review.
  Only fields selected on the connection enter a proposal.
- `assert_editable_metadata` checks source ownership. Apply saved patches
  to a copy with `apply_native_metadata`. The prior public projection,
  membership, order and access settings stay separate. Verify referenced
  assets and rendition keys before persistence. A remote reference cannot
  be stored directly as a local cover.
- Reserve routes in the scoped graph and validate revision increments
  before the host's conditional transaction. Check all source revisions,
  organization ownership, actor grants and the command receipt in the same
  commit. A proposal, hash or graph calculation never authorizes a write.

The identity encoding preserves the original server's en-US key sort,
numeric property enumeration, ECMAScript numbers and UTF-8 JSON bytes.
A null description hashes like empty text. The native cover timestamp
does not affect the field hash. Consumers must retain an absent metadata
revision in a proposal key even though the visible revision defaults to
zero. The planner rejects mismatched endpoint identities and cross-collection
reuse of a reserved connection ID. Invalid counters and non-string cover
keys fail closed.

## Local checks

From the repository root after installing and building the workspaces,
run `cargo test --locked --manifest-path rust/packages/collection-metadata/Cargo.toml`
and `node scripts/verify-collection-metadata-rust.mjs`. The example binary
accepts only local test fixtures. No live platform or storage is needed.

## Metadata commands

Use `service::execute` for initialize, relate, refresh, configure-preview,
propose, copy-preview, apply, reject, pause, resume and detach. Implement
`service::Host` against trusted current records in one tenant, Creator and
home cell. Supply read-only adapters and sanitized errors, including for
reads on behalf of a saved authorizer. Validate every endpoint binding
and cover reference. A native publication change updates the independent
presentation map. It never invokes a provider or publishes a Work.

A successful plan holds the private working state, any updated collection
and graph, the original graph revision, result ID and the set of actors
whose permission must remain valid. The set includes actors successfully
checked before an adapter read that subsequently failed. Preserve failures
such as a paused refresh and the resulting audit event. Discard any working
copy on error. A preview of a route change checks the graph without acquiring
a reservation. Once a change is approved the host must recheck the graph
and commit it with the other changes.

The host owns the lease and idempotency receipt. Bind a stable command ID
to the operation, body, caller and resource. Recheck authority on replay.
Require the expected metadata, collection, organization and graph revisions.
Increment the metadata state revision and append the command receipt before
calling `validate_metadata_commit`. Conditionally persist the plan and audit
entries in one transaction or reject the entire update. These functions
do not schedule background work or sign import requests.

Run `node scripts/verify-collection-metadata-commands-rust.mjs` for command
and transition comparisons with deterministic local observations. Include
the existing field and graph suite when changing this service.
