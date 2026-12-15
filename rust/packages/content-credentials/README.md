# Content credential marker inspection

`ubeeq_content_credentials::inspect(bytes, inspected_at)` matches
`inspectContentCredentials` in the processing package. Supply an observation
timestamp from the host clock. The result borrows that timestamp. It has no
reference to the input media.

The reader examines at most the first 2 MiB. Matches are case-insensitive,
with the same Latin-1 byte semantics as the existing contract. A generation
candidate takes precedence over an assistance candidate. Without a
credential marker both candidate and evidence fields are absent. Existing
generic creation and editing markers do not imply an AI candidate.

The result always reports `verification: "not_performed"`. Text markers
can be absent, incomplete or arbitrarily inserted. Keep signature verification,
asset binding, trust decisions and authorization separate. Never use these hints
to prove provenance or approve publication.

## Local validation

Run `cargo test --locked --manifest-path rust/packages/content-credentials/Cargo.toml`
and `cargo clippy --locked --manifest-path rust/packages/content-credentials/Cargo.toml --all-targets -- -D warnings`.
After building the processing workspace and fetching the locked Cargo
dependencies, run `node scripts/verify-content-credentials-rust.mjs` from
the repository root. The fixture driver runs offline.

This additive Rust library has no runtime Node dependency. Consumers must
pin a reviewed revision and check their own metadata mapping. It changes no
TypeScript exports, stored formats or downstream dependency revisions.
