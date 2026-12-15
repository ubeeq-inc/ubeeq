# Collection release readiness

This library implements the public core collection release readiness rules
for Rust workers. It reads values supplied by the caller. It does no network
access, persistence, authentication or publishing.

Call `evaluate` with a release ID, its immutable requirement list, current
observations, the readiness rule, scoped link dependencies and the observation
cutoff. `instant` accepts a timestamp with an explicit offset. `destination_key`
encodes the ordered provider, account, connection, target and post type tuple.
`Readiness::to_json` returns the same fields and hold order as
`evaluateCollectionReleaseReadiness`.

Only the caller can establish which tenant, Creator, cell and actor own a
release. Re-read authoritative publication records and apply those checks
before evaluating. A queue success, a previous readiness result or a client
claim cannot serve as a publication observation. Save changes conditionally
against the same records, authority, lease and release revision. Readiness
alone never permits delivery.

Each confirmed result needs an exact copy, revision, placement, audience
and observed publication time. A link can require extra copies. Work counts
include every selected work once, and a work is confirmed only when every
required copy is confirmed. Missing link destinations remain visible as
holds. Two observations for the same result in this release resolve neither
copy. An invalid frozen manifest returns `InvalidInput` before any progress
is reported.

## Verification

Run the following from the repository root using Node 22.5 or newer and
the repository Rust toolchain. The comparison script uses the local core
package as its reference and passes synthetic inputs to the Rust example.

```sh
npm ci
npm run build --workspace @ubeeq/core
cargo test --locked --manifest-path rust/packages/collection-release/Cargo.toml
node scripts/verify-collection-release-rust-parity.mjs
```
