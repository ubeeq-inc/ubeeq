# Current Cognito accounts

This unpublished Rust adapter implements the current-account and authorization-
subject reads of `CognitoIdentity` in `adapters/aws`. The trusted host supplies its
actual SDK client, pool and explicit `SubjectIdMode`; there are no credential or
endpoint environment reads in this library.

`get_account` preserves the original account-state precedence and timestamps.
`get_authorization_subject` performs its own fresh account lookup, then reads all
current group pages, retains insertion order and rejects duplicate attributes,
conflicting scope and invalid/repeated pagination tokens. Canonical-sub mode
resolves a provider username through exact-sub inventory and re-reads that user;
ambiguous or changed identity never becomes a different account. There is no
arbitrary page-count truncation. Legacy username mode remains explicit.

The real SDK retains responsibility for endpoint resolution, signing, credentials,
transport and configured retries. A per-call interceptor retains the original
wire fields after deserialization, including when a generated output builder
rejects an omitted field. Domain checks must distinguish missing evidence from
generated defaults such as `Enabled=false`; the interceptor does not invent a
valid account or mask a failed HTTP response. The adapter preserves the relevant
Node JSON response-field and timestamp interpretation before these checks.

Returned JSON account/subject facts are neither an authenticated session nor
permission to act for a Creator. Callers must verify their principal realm and
account binding, check current durable profile/role/membership evidence, and
enlist meaningful absence and revision guards in the actual accepting transaction.
Current group membership alone does not grant a background worker administrator
authority. JWTs, session lifetime, application initialization and repository
authority are outside this adapter.

Qualification uses the unchanged Node adapter and both real Cognito SDKs against
identical loopback responses with synthetic credentials. It compares serialized
account/subject values, error name/message and the complete ordered operation,
pool, username, filter, limit and pagination sequence. Optional JavaScript
`undefined` fields follow their ordinary JSON omission. Signed request scope and
content type are asserted, including actual transient/throttling retries.

```sh
cargo +1.100.0 test --locked --manifest-path rust/adapters/aws-identity/Cargo.toml
node adapters/aws/scripts/verify-current-account-rust-parity.mjs
```

Consumers must explicitly adopt this source with their own Cargo lock and
qualify the complete composed authority and configured lifecycle. The reviewed
Cognito SDK version is compatible with the existing shared AWS dependency cohort;
this repository changes no downstream pins or Node exports. No application
readiness, deployment or backend-retirement permission is established here.

The trusted qualification runner can set `CURRENT_ACCOUNT_RUST_MANIFEST` and
`CURRENT_ACCOUNT_NODE_ROOT` to exercise a consumer's actual lock and retained
Node checkout. Receipts identify the executed library, manifest/lock and Node
source hashes separately from the public comparison tool. Consumer receipts
belong in the consumer's repository; these options do not affect the adapter.

## Customer sessions

`Accounts::current_customer(application, subject)` first checks the pool
schema, claims trigger version, and write permissions of every app client.
The application ID comes from trusted host configuration. The lookup then
reads the provider user, live account, and current authorization subject.
It reports whether initial password setup or standard sign-in is required.
Treat missing or failed evidence as denial. Never return the internal
identity object directly to a caller.

The method reads provider evidence only. A host must still bind the live
Commerce session and revalidate profile, role, and membership at acceptance.
Password authentication and provider mutations require separate operations.

Run the SDK comparison from the repository root with
`node adapters/aws/scripts/verify-current-account-rust-parity.mjs --customers`.
Omitting the flag keeps the original account and subject comparison usable
with consumers pinned to earlier drivers.

## Password setup and changes

Use `Accounts::prepare_password` with a verifier bound to the trusted
pool and application. For changes the verifier must authenticate the access
token signature, issuer, use, application, subject, time claims and customer
scope. The adapter checks GetUser against the expected user and scope.
A challenge returns a requirement to complete standard sign-in.

Consume the single-use permit only after the host revalidates the session
and current authorization and durably accepts the operation. A write uses
one SDK attempt. Preserve the successful receipt, including the provider
request ID when available. An uncertain response requires reconciliation.
Never persist the permit or expose credentials in diagnostic output.

The loopback SDK suite adds setup and change cases with
`node adapters/aws/scripts/verify-current-account-rust-parity.mjs --customers --passwords`.
It substitutes synthetic token verification and compares the remaining
SDK requests and outcomes with the reference implementation.

Call `Accounts::provision_verified_email` only after verifying a mailbox proof.
It suppresses invitations and reconciles an uncertain create by reading the
canonical identity. The caller must enforce current customer eligibility
before linking the identity or issuing a session.
