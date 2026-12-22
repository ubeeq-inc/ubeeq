# Creator collection commands

This unpublished Rust library implements the storage-independent rules for
compatibility records in `CreatorCollectionService`. A host provides scoped
rows and commits the proposed changes. This library performs no I/O and
requires no running JavaScript service.

## Contract

- Derive the tenant, Creator, cell and actor from trusted host state. Call
  `Scope::authorize` with the decision for the specific operation. Check
  the actor again at commit. Keep a scope within one request and one cell.
- Use `get` for a direct lookup. Apply `visible` before joining ordered
  memberships in lists. Recovery views must opt in to deleted records.
- For `create` and `update`, provide a complete normalized record. The
  caller owns title limits, timestamps, draft defaults and slug policy.
  Preserved aliases come from the previous record. Discard caller-supplied
  replacement history. Check any cover against a current private asset.
- A snapshot can detect a conflicting alias early. Both slug modes require
  a conditional reservation of all applicable aliases when writing. Never
  infer uniqueness from a secondary index alone.
- Pass complete Work records from the selected cell to `replace`. Only
  write the ordered membership rows. The returned view includes joined
  Work IDs for the caller. An empty selection removes every membership.
- `remove` proposes a tombstone. Preserve history, bytes and usage
  evidence. A host must check lifecycle restrictions such as existing
  publications before it requests removal.

The host must also enforce revision, status and expected-order checks
when its adapter supports those contracts. Guard ownership, authority,
assets, Works and previous state in the same transaction as the change
and audit. Resolve an uncertain commit using a durable receipt before
retrying. Do not use these compatibility commands to bypass a revisioned
management flow.

## Local verification

After `npm ci` and `npm run build --workspace @ubeeq/core`, run

```sh
cargo fetch --locked --manifest-path rust/packages/creator-collections/Cargo.toml
cargo test --locked --offline --manifest-path rust/packages/creator-collections/Cargo.toml
node scripts/verify-creator-collections-rust-parity.mjs
```

The differential test checks six operations against the original service.
It compares the adapter proposals, responses and errors on synthetic data.
It does not exercise a particular HTTP host or database.
