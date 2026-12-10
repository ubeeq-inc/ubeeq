# Owned upload content

This unpublished Rust package implements the provider-neutral byte-transfer
contract in `packages/storage/src/bounded-upload-content.ts`. It checks the exact
Creator/cell prefix, body size and SHA-256 before calling a real internal accept
port or a one-part HTTPS transport. The optional lifetime restriction is a
synchronous Rust callback and grants no authorization.

The caller must supply the actual server-owned capability or its original
persisted journal record, not a request-supplied URL. Current authorization,
quota, capability publication and recovery belong to the caller. A failed PUT
does not establish physical absence. Callers must reconcile it through their
durable upload protocol before closing a reservation or forgetting bytes.

`NativeHttps` sends the exact owned bytes, rejects redirects, applies a
60-second request timeout, and drops provider responses without collecting their
bodies. Its optional additional trust roots are explicit host configuration.
It does not disable certificate verification. The prefix helper performs no URL
decoding and rejects ambiguous path segments.

```sh
cargo +1.100.0 test --locked --manifest-path rust/packages/storage/Cargo.toml
node scripts/verify-upload-content-rust-parity.mjs
node scripts/verify-upload-content-native.mjs
```

The native comparison generates disposable local CA/server certificates using
OpenSSL and compares the actual Node and Rust HTTPS transports against a
loopback fixture, including an unfinished 1-GiB response and redirects. Generated
keys and certificates are removed after the test. File-stream transfer and
application job/financial lifecycles are separate contracts.
