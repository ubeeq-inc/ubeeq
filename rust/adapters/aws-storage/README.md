# Recoverable S3 direct uploads

This unpublished Rust crate implements the existing `S3DirectUploadAdapter`
protocol in `adapters/aws/src/index.ts`: scoped initiation, immutable-version
completion, completion recovery, and durable physical sealing. It supplies an
actual AWS SDK port and an injectable S3 boundary for local qualification.

The host supplies the configured bucket/client and current cell/Creator scope.
These are restrictions, not authentication evidence. Bind the bucket/client to
the trusted tenant or instance and derive the scope from current ownership;
never derive authority from the submitted object key or upload identifier.
Product policy, quota, durable domain jobs and accepting transactions remain
with their callers.

`document::Document` preserves the original opaque upload-ID JSON format,
including unknown object fields, member order, JavaScript numeric formatting and
numeric property enumeration. It does not enable `serde_json/preserve_order` in
downstream crates. Existing standard/base64url capability identifiers remain
readable. Initiation supports ISO/RFC3339 expiry values supplied by the host.
The signed lifetime uses the original floor/clamp rules (1–900 seconds).

Completion verifies the current checksum, byte count, type, scope metadata and
physical version. Caller-supplied `writtenAt` is removed; a returned write time
comes from the provider's `LastModified`. Only an actual NotFound/404 completion
response means absence. Other failures require recovery.

Sealing reads current physical evidence and either returns an accepted object or
creates a conditional zero-byte fence and verifies its version, checksum and
metadata. It retains the original three-attempt budget and stops on a forbidden
write. It never deletes a version or adds a delete marker. The returned fence
must remain current: [S3 conditional writes can succeed after a current delete
marker](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html).
The host must qualify actual versioning, writer restrictions and deployment
configuration; these library tests do not certify live storage or a whole API.

The provider-neutral prefix and owned-byte HTTP transport live in
`rust/packages/storage`. This adapter depends on that package, not on any product
repository. Adoption requires a reviewed source pin and qualification with the
consumer's own Cargo lock and application lifecycle. No downstream pins or Node
exports are changed here.

Qualification commands, with Rust 1.100.0 and the ordinary Node build installed:

```sh
cargo +1.100.0 test --locked --manifest-path rust/adapters/aws-storage/Cargo.toml
node adapters/aws/scripts/verify-s3-upload-rust-parity.mjs
node adapters/aws/scripts/verify-s3-sdk-rust-parity.mjs
```

The first comparison executes the actual Node adapter, scripting only S3 and
presigner ports. The second uses the actual Node and Rust SDKs against loopback
HTTP fixtures. It compares protected paths, headers, body and results; the SDKs'
optional `x-id` operation marker is checked and excluded from resource identity.
The native signature test requires every integrity field to be signed and every
application-set signed header to be present in the returned capability. No test
calls a live provider or uses personal credentials.

`reads::Reader` adds fixed-bucket immutable GETs for trusted host callers. It
uses the configured client/bucket and optional canonical cell/prefix restriction;
an input reference cannot select a different bucket. It preserves the returned
version, content type and original metadata instead of treating metadata as
integrity proof. Callers must compare actual bytes and version with their owned
saved evidence. Collection is explicitly bounded by the caller's byte ceiling,
including chunked bodies; an excess reports `ObjectReadLimitExceeded`. This
bounded API does not claim the Node SDK's allocation or transport-retry behavior.

`Reader::open_read_stream` preserves the Node `S3ObjectStorage.openReadStream`
contract without whole-object collection. It requires the configured bucket,
an unchanged physical key and a non-null exact version, applies the configured
cell restriction, and checks the actual returned version and safe content length.
The returned `OpenedStream` yields actual SDK chunks and owns an idempotent
`close`; dropping it also releases its body. It retains optional checksum/write
time and content type/scope defaults. Provider checksum metadata is not byte
integrity evidence.

`Reader::open_verified_stream` validates a receipt before provider I/O and binds
the body to the provider-neutral `ubeeq-storage::original_stream` verifier. Its
`inspection()` becomes available only after exact byte count and SHA-256 match
at actual EOF. Closing after the expected number of bytes but before EOF cannot
produce an inspection. Current source ownership and policy must still be checked
by the caller, including after source I/O when its accepting workflow requires it.

```sh
node adapters/aws/scripts/verify-streamed-original-reads-rust-parity.mjs
```

This comparison executes unchanged Node stream/inspection code and both actual
S3 SDKs against one loopback provider. It covers signed key/version selection,
scope/error precedence, optional metadata, complete multi-chunk bodies, receipt
and hash rejection, and early disposal observed by the actual HTTP producer.
The fixture constructs body chunks incrementally and uses synthetic credentials.
No application or live-provider qualification is implied. Consumer adoption
requires an explicit reviewed Rust pin and its own composed lifecycle proof;
this change updates no downstream compatibility manifest or Node entry point.

## Signed S3 downloads

`delivery::PresignedDelivery` signs a GET request using a host-supplied client,
physical bucket and optional cell restriction. Supply a trusted cell for
cell-scoped storage. The caller must authorize the exact object, pass its
version ID for immutable reads and check current access before releasing the
result. Treat the returned URL as a bearer credential.

The adapter accepts an RFC 3339 expiration and a trusted signing time. It
preserves the requested deadline and rounds the signature lifetime down to
whole seconds, clamped to one second through seven days. Reject expired
requests before calling if the application requires a hard cutoff.

Run `node adapters/aws/scripts/verify-s3-delivery-rust-parity.mjs` after building.
The comparison checks both SDK signatures with synthetic credentials, verifies
version selection and expiration, and exercises cell and path rejection.
It makes no storage requests. Set `S3_DELIVERY_PARITY_RECEIPT` for a record
of fixture, source and result hashes without the signed URLs.

## Admission, completion and recovery of retained originals

The optional `originals` feature implements the source upload library's
`Originals` port. Pass a regional client, the current trusted instance,
tenant, Creator, cell, region and bucket, and any configured key prefix to
`originals::OriginalStorage::new`. Use this same storage binding for recovery,
closure and cancellation. The host still owns the durable repository and
the usage ledger.

Use `issue` only with the file ID from the trusted host binding, the
request from the admission port and the host clock. The generated
capability is private. Never log it or return it before the admitting
transaction has checked access and quota. A signature needs at least a
whole second left on the original deadline. An expired or longer than
15-minute request fails before signing.

For direct uploads, `finish_provider` verifies the conditional write
using the stored ticket. The client has already sent the bytes.
`read_version` independently verifies a completed journal during
reconciliation. A different current version cannot prove the outcome
even if its checksum matches. Only the host can commit file readiness.

Only the existing one-part conditional upload protocol is supported. The
adapter checks the decoded ticket against the journal before making a request.
The trusted removal target comes from the library after the host has recorded
positive usage and the immutable intent. A matching empty current version
prevents later conditional uploads. Only the recorded payload version can be
removed. A lost response requires observing its absence and rechecking the
permanent fence. A denied or ambiguous read never permits a credit.

Use a versioned bucket and preserve the current fence and its metadata. A
storage policy that expires fences or removes current versions independently
must be reconciled before enabling cleanup. Hosts need version-specific reads,
conditional writes and permission to delete the specified content version.

With the `originals` feature, `OriginalStorage::remove_owned_asset` accepts
a bound `OwnedAssetVersion` for a generated asset. It checks the configured
home and upload identity before using the same conditional fence and
version-specific removal protocol. The result is an absence proof. The
host owns authorization, reference checks, journal recovery and billing.
The local verifier exercises both target types with a loopback service.

After building the workspace, run these checks from the repository root.

```sh
cargo +1.100.0 fetch --locked --manifest-path rust/adapters/aws-storage/Cargo.toml
cargo +1.100.0 test --locked --offline --features originals --manifest-path rust/adapters/aws-storage/Cargo.toml
node adapters/aws/scripts/verify-original-removal-rust.mjs
```

The comparison runs both SDKs against loopback with synthetic credentials.
It exercises preconditions, changed and missing versions, denial, unexpected
acknowledgments, recovery and late completion. It cannot qualify a live bucket,
its policy, or a host's ledger.
