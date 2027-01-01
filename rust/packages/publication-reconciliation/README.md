# Publication reconciliation

`ubeeq-publication-reconciliation` compares editable JSON metadata in Rust. It implements the local comparison and resolution contracts from `@ubeeq/integrations` without a Node service, credentials or network access.

## Inputs and results

- Give `compare` the last synchronized, current local and most recently observed remote snapshots. Each field in the result includes its original values when present. A missing property is distinct from an explicit null. Only different changes to the same field conflict.
- Use `observe` to capture an owned observation. With no baseline it uses the remote snapshot. It retains an existing baseline while the two sides diverge. Supply the observation timestamp explicitly.
- `stable_json` compares arrays as unordered collections while retaining duplicates. Object keys and serialized array elements use the English (US) collation of the reference fixtures. Changed field names use UTF-16 code unit order. Only use this contract for fields where reordering is immaterial.
- `ghost::EditablePublication` projects editable fields and supplies the original defaults. Its `publication_hash` uses the saved field and tag order. Use this ordered projection for stored Ghost fingerprints.
- `resolve` requires explicit confirmation for every choice. A detached copy excludes keys specified by the caller. Supply only safe, editable fields. Keep existing IDs, delivery commands, schedules, grants and remote links out of new drafts unless a separate operation authorizes them.

The library returns values to its caller. Check permissions, scope, versions and remote identity in the adapter. Keep secrets and raw provider responses out of the input, cap payloads before parsing, and persist accepted changes with a conditional write. A successful comparison never grants permission to publish or overwrite a remote revision.

## Local checks

From the repository root, build the integrations package with its workspace dependencies and fetch the locked Cargo dependencies. Then run

```sh
cargo test --locked --offline --manifest-path rust/packages/publication-reconciliation/Cargo.toml
LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 node scripts/verify-publication-reconciliation-rust.mjs
```

The comparison uses synthetic JSON fixtures and the built TypeScript contracts. Node is needed only for this development check.
