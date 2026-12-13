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

## Exact original streams

`original_stream` implements the incremental receipt verification contract from
`packages/storage/src/original-stream.ts`. `validate_receipt` checks a non-null
immutable version, positive safe byte count, lowercase SHA-256 and the host's
positive safe byte allowance before a provider stream is opened. The maximum
is an integer in the Rust API; fractional JavaScript inputs are invalid.

`ObjectStream` supplies provider metadata, individual byte chunks and idempotent
synchronous disposal. `VerifiedStream` owns this stream and checks the complete
receipt metadata, bounds every chunk, and hashes without collecting the object.
Only successful observed EOF with exact size and checksum creates `inspection()`.
Matching the byte count before EOF, early close, an interrupted read, a checksum
failure or dropping the consumer cannot create that result. Drop and every
failure release the actual body, including an abandoned pending inspection.
`inspect` consumes the same verifier when a caller only needs the integrity
result. A streaming consumer may stage chunks to a private file, but must wait
for verified EOF before accepting that file.

This proves the bytes of an explicitly supplied physical receipt. It does not
prove current source/Creator ownership, safety policy, successful file staging,
durable output custody, job completion or financial settlement. Those remain
the accepting application's obligations. The provider adapter's real SDK proof
is `node adapters/aws/scripts/verify-streamed-original-reads-rust-parity.mjs`.

## Streaming uploads

The `upload_stream` module accepts a lazy stream of byte chunks for the
private upload contract in `packages/storage/src/bounded-upload-stream.ts`.
Pass the original trusted capability, current cell and Creator scope, and
current Unix time in milliseconds. Use bounded chunks and keep the source
file owned by the job until the transfer and recovery checks finish.

`write_accept` requires the adapter to read through verified EOF.
`write_https` uses one HTTPS PUT with the declared content length. It holds
the last chunk until length and SHA-256 match and the source reaches EOF.
The request deadline uses the remaining grant lifetime capped at 15 minutes.
Dropping the transfer future stops polling it. Callers must reconcile a
cancelled, failed or interrupted write before releasing quota or retrying.

Run `node scripts/verify-upload-content-stream.mjs` for differential
adapter checks and `node scripts/verify-upload-content-native.mjs` for
buffered and streamed transfers over local TLS.
