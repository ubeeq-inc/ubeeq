# Local Commerce access

Use an existing database initialized by the local Commerce adapter. Each
operation takes a mutable SQLite connection and opens an immediate transaction.
The clock is sampled after the write lock is acquired. The adapter uses the
existing records and uniqueness tables without a schema migration. It does
not read encrypted member credentials.

See the [Commerce contract](../../packages/commerce) for the required
identity checks and collection refresh.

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
