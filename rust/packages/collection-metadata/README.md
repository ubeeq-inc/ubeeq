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
