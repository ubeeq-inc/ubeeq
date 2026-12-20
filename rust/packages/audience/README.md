# Audience decisions in Rust

This crate implements the mailing list, free offer and session photography
operations from `@ubeeq/audience`. It does not send mail, load a database,
interpret a login or authorize access to an asset. The application owns
those operations. No JavaScript process is needed by the Rust functions.

## Host contract

- Resolve the tenant, home cell and Creator from trusted routing and
  authenticate the caller where required. Use a scoped repository for
  every lookup, including subscriber IDs, grants, sessions and rate keys.
  A matching record ID alone does not grant access.
- Load a fresh profile, authority and relevant records. Supply the current
  UTC clock in milliseconds, a trusted client IP and a configured HTTP or
  HTTPS application origin. Use HTTPS for hosted links.
- Save a `Change` only if the previous record still has the expected
  revision. Bind the profile, authority and scope to that transaction.
  Include durable, private delivery work and a request receipt in the
  same commit where applicable. A conflict requires fresh inputs and a
  bounded retry. Resolve an uncertain commit from its receipt before
  creating another token, booking, grant or message.
- Release a reply only after its commit. Dispatch from the saved outbox
  using the same intent. Reconcile an uncertain delivery before retrying.
  Store private records and email content encrypted. Never log tokens,
  codes, pending requests or delivery payloads. Build explicit response
  projections. A full subscriber or photography record contains private
  state and must never be returned to a visitor.

## Compatibility

The serialization contract uses the existing camelCase names and
millisecond clocks. Mutable subscriber, counter and photography records
reject unknown fields to avoid discarding them on rewrite. Preserve the
original record for review if it cannot be decoded. The host owns profile
edits and must retain any additional fields.

Reserve the per-IP counter once per signup attempt, before checking the
subscriber cooldown. Retain it on an email-rate rejection. The subscription
notice carries the confirmation token in the URL fragment. Only its digest
belongs in the pending request. A confirmation consumes that request and
advances the subscriber by two revisions to preserve the original final
revision. The host must commit that update and any create-only grant
atomically. The private unsubscribe token retains the original link
contract. A removed offer cannot issue a grant. Check the current profile,
grant and enabled offer on every download, then check media rights and
the exact asset binding in the host.

For photography, commit the outer `verify_code` change even on a rejected
inner reply. Expired sessions and failed attempts must stay recorded.
A definite delivery failure can invalidate only its own challenge using
`failed_delivery`. Check gallery membership on every read and download.
Persist booking requests against the state revision so competing requests
for the same slot cannot both succeed. A malformed stored slot timestamp
is treated as unavailable.

## Local verification

Run the following commands from the repository root with the pinned Rust
toolchain and Node 22.23.5.

```sh
npm ci
npm run build --workspace @ubeeq/core --workspace @ubeeq/audience
node --test packages/audience/test/*.test.mjs
cargo fetch --locked --manifest-path rust/packages/audience/Cargo.toml
cargo fmt --check --manifest-path rust/packages/audience/Cargo.toml
cargo test --locked --offline --manifest-path rust/packages/audience/Cargo.toml
cargo clippy --locked --offline --all-targets --manifest-path rust/packages/audience/Cargo.toml -- -D warnings
node scripts/verify-audience-rust-parity.mjs
```

The final command invokes the ignored comparison test over a private
subprocess pipe. It uses synthetic records, a fixed clock and in-memory
mail capture. It verifies generated identifiers and digest relationships
before comparing outcomes, text, revisions and stored fields. It does not
qualify a host's authentication, database, mail delivery or deployment.
