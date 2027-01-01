# Editable Ghost snapshots

`ubeeq-ghost-snapshots` implements the editable field projection and stored hash contract from `@ubeeq/integrations` in Rust. It has no network, runtime Node dependency, or credential requirement.

Deserialize `EditablePublication` from an authorized publication or a normalized remote observation. Call `snapshot()` for the ten comparable fields. Optional text uses the original empty values and the canonical URL policy defaults to `ghost`. An unsupported or missing visibility fails deserialization. Workflow and credential fields never enter the projection.

Use `publication_hash()` for persisted fingerprints. The field order and original tag order matter to this hash. A generic comparison may separately treat tag order as immaterial. Adapters remain responsible for validation, authority, version fencing, conflict resolution and storage. No operation here authorizes a remote change.

Build the integration package with its workspace dependencies and fetch the locked Cargo dependencies. From the repository root run

```sh
cargo test --locked --offline --manifest-path rust/integrations/ghost/Cargo.toml
node scripts/verify-ghost-snapshots-rust.mjs
```

The development comparison uses the built TypeScript contracts and synthetic inputs only.
