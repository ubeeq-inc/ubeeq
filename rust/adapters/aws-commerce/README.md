# DynamoDB Commerce records

`Store` implements encrypted Commerce record transactions and session
revocation. Supply the AWS SDK client, table, deployment ID, state encryption
secret and partition and sort key names from the trusted host configuration.
Use `pk` and `sk` for the default schema. The host must authorize the caller
and bind the deployment to its tenant and cell before opening the store.
Never derive these values from an HTTP credential.

The storage format matches the DynamoCommerceStore snapshot. Strongly
consistent queries follow HEAD and validate chunk numbering, SHA-256 and
AES-256-GCM authentication. Each mutation stages a new generation, then
conditionally publishes HEAD with a unique transaction token. A later
successful write can collect older generations and abandoned staging rows.
Cleanup is best effort. Logical revocation does not prove physical erasure.

Use `Store::transaction` for synchronous record operations inside an async
handler. Call `Store::repository` with the active Tokio runtime handle from
a bounded blocking worker to use the synchronous member repository.
Keep provider effects outside the callback. A stale revision requires a
fresh read and a new authorization decision. Only idempotent session
revocation automatically retries known conflicts. Storage errors may include
a lost response after commit. Reconcile durable state before retrying effects.

This adapter preserves connection and audit data in the snapshot. It does
not implement provider connection leasing. Record lists use ordinal ID
ordering. Callers that need locale-aware ordering must apply it explicitly.

## Local checks

After `npm ci` and `npm run build` at the workspace root, run
`cargo test --locked` here. The integration test uses both AWS SDKs with
synthetic credentials and a loopback server. It exercises pagination,
cross-language encryption, expiry, rollback, conflicting writers, lost
responses and revocation. Node is only used for the reference fixture.

## Cognito password authority

Enable the optional `cognito` feature to use `cognito::CognitoAuthority`
with the Commerce managed password protocol. Supply a `CustomerHost` that
checks the active profile, roles and Creator membership and verifies signed
access tokens for the same pool and client. Use a bounded blocking worker
with the host's Tokio handle. Keep the tenant and cell fixed throughout.

The adapter obtains a single-use provider permit, waits for durable Commerce
acceptance and only then sends the write. An uncertain provider result stays
unresolved until evidence supports reconciliation. Never replay a write on
the assumption that a missing acknowledgement means failure.

For verified email redemption, implement `RegistrationHost` on the customer
host. Check current roles and profile eligibility before registration and
create the private profile conditionally. Preserve existing profiles on retry.
