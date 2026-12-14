# Local Commerce access

The default `access` feature preserves JSON insertion order for collection
revisions and gift identities. Account-only hosts that require sorted JSON
maps for other persisted hashes should set `default-features = false` on
both Commerce crates. Cargo unifies features across the dependency graph.
Do not enable `access` elsewhere in a host that depends on sorted maps.


Use an existing database initialized by the local Commerce adapter. Each
operation takes a mutable SQLite connection and opens an immediate transaction.
The clock is sampled after the write lock is acquired. The adapter uses the
existing records and uniqueness tables without a schema migration. Use `resolve_member` to resolve the current account before reading
access. Supply the deployment's existing encryption secret and a scoped
identity authority. Member resolution and session authentication open encrypted member records.
The adapter uses the existing AES-256-GCM envelope with a fresh nonce for
each write. An invalid encrypted record fails the transaction. No
credentials are required for local fixtures.

See the [Commerce contract](../../packages/commerce) for the required
identity checks and collection refresh.

## Session authentication

Use `resolve_auth` with a tenant-bound session authority for an account
credential. A missing session returns `Ok(None)`. Treat authority, recovery
and storage errors as failures. Never fall back to a customer ID from
the request. Use `revoke_session` for idempotent sign-out. A
`customer_subject` lookup alone grants no account permissions.

## Local SDK authority

Construct `identity::Identity` with the existing local SDK database and
a host implementation of `identity::Profiles`. Pair the correct deployment
and cell with the Commerce database. The SDK connection must be separate
from the Commerce writer. The adapter uses the existing account, session
and password receipt tables, including migrations 021 and 023.

The host supplies scoped profile access, ordinary customer eligibility and
password authorization. During credential exchange and recovery, join the
provided SDK connection for reads under the immediate writer. Do not open
another writer or make external calls from those callbacks. The Commerce
commit is independent of the SDK transaction. Recovery only reads SDK
receipts and never rewrites credentials.

## Local password operations

Use `PasswordAccounts` with `identity::Identity`. Supply both deployment keys,
the account configuration, rate action names and a trusted UTC clock.
Call `sign_in` for password login. For `update`, supply the session credential
and use `None` for initial setup or `Some(previous_password)` for a change.
Do not derive the operation from a missing or malformed request field.

The SDK adapter preserves scrypt compatibility with the existing 24-byte
random salt encoded as hexadecimal and a 64-byte derived key. It rechecks
the credential and current role assignments under the SDK writer. Password
updates and receipt insertion share that writer with SDK session revocation.
Commerce records retain only the operation intent and receipt. Run these
synchronous, memory-intensive operations on bounded blocking workers.

## Differential test

From the repository root, install dependencies with `npm ci` and run
`npm run build` using Node 22.5 or newer with SQLite enabled. Then run

```sh
cargo test --locked --manifest-path rust/packages/commerce/Cargo.toml
cargo test --locked --manifest-path rust/adapters/local-commerce/Cargo.toml
```

The fixture creates two temporary databases through the Node adapter.
The test compares grants, projected assets, persisted rows and unique
keys across implementations. Only generated audit and role job UUIDs
are normalized. Additional checks exercise concurrent claims, reopening,
foreign scope rejection and rollback after a failed audit insert.

## Dynamic contents

Use `access_with_refresh` with a trusted `CollectionSource`. Its guard
covers the latest offer read, the eligibility check, preparation and the
accepting transaction. Preparation can call the shared image catalogue
implementation. SQLite holds no transaction while external storage runs.

The integration tests compare the existing collection preparer and
Commerce service with Rust using synthetic images and isolated stores.
They exercise matching revisions, removal and restoration, duplicate
members, expired periods, revoked gifts, invalid assets, operational
notices and private object descriptors. Race and rollback tests check
that a concurrent publisher wins and that retries after a failed audit
use the same private object identities. The test storage is a recording
fixture. Live object storage and provider delivery are outside this test.

For an HTTP binding, pass a typed `AccountRequest` to
`PasswordAccounts::handle` inside the host's operation guard. Use trusted
connection metadata for the source. Keep the same rate action key across
workers and versions. Keep credentials, passwords and successful sign-in
responses out of logs and shared caches.

The `customer_profile` entry point accepts a trusted member actor and the
existing database encryption key. Ephemeral records and their secondary
keys are removed together inside the selected deployment transaction.

Use `customer_library` with the encrypted member store, a trusted collection
source and the authenticated actor for purchase history or active access.
The lower-level `history` function expects an already authenticated Commerce
subject and refreshed collections. It commits gift claims atomically with
the history read. The access tests compare local SQLite fixtures against
the Node service and exercise customer erasure during preparation.

Use `encrypted_transaction` with the existing payload key for webhook
operations. Event payloads use the same AES-GCM envelope as the Node store.
The surrounding event metadata remains queryable. Compare the original
`payment_connection` snapshot before settlement. Verification revisions,
connection audits, access changes and job completion commit atomically.
