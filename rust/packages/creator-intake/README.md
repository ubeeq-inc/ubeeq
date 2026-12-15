# Creator intake

This unpublished Rust crate implements the request and storage contract in
`packages/runtime/src/creator-intake.ts`. It has no HTTP or database dependency.
A host calls `create` with a validated `Intent` and implements `Host` and
`Transaction`.

## Host responsibilities

- Authenticate the caller and derive the instance, actor and home from
  trusted context. Check current authorization on every transaction, including
  receipt reads. Validate nonempty names and normalize the handle before
  admission. Compute the optional lowercase SHA-256 fingerprint over all
  additional normalized profile settings. Never accept it from the client.
- Preparation is read-only. Capture a complete, guarded inventory for any
  uniqueness, access and quota checks. Validate its generation again in
  `insert_creator`. Reserve the handle, write the initial Creator and any
  required ownership, audit, billing or outbox records in the same transaction.
  Never initialize an existing Creator through this API.
- Reads must include staged writes. The initial saved record has revision one
  and retains every requested field. The runtime stages the empty collection
  directory and, for keyed requests, the intake receipt. Conditional inserts
  must reject collisions. Verify read conditions and commit all records at
  `finish`. Discard any unfinished transaction.
- Only activate external work after commit, using durable evidence and
  rechecking current permissions. Distinguish an unknown commit from a
  definite rejection. Never expose raw host errors to a caller.

## Initial retained storage

During `insert_creator`, the adapter receives a `NewCreator` borrowed from
the accepting transaction. Use `record()` for ordinary storage or
`retained(tenant, seeds, fits)` to plan the original retained layout. The
tenant and initial entity list are trusted host inputs. The returned plan
contains the marked Creator, all entity headers and chunks, and a cohort
whose inventory covers the exact physical IDs. Insert all of them together.
The plan itself grants no authority to activate, import or migrate a Creator.

The codec preserves JSON property order and JavaScript number formatting.
Integers with no exact JavaScript representation are rejected. The sizing
callback receives each logical host record without storage-managed metadata.
Include those fields, index keys and any physical wrapper in the actual size
check. When the inline record does not fit, the encoder uses 120,000-byte
chunks. If a chunk, header or cohort cannot fit, reject the transaction.

## Replay

A keyed request derives both IDs from the SHA-256 digest of the UTF-8 JSON
array of instance, actor and request key. Changing cells or regions does
not produce a second identity. A matching receipt returns the current
Creator, including any subsequent edits. Conflicting intent and inconsistent
ownership or location return distinct errors. Recovery after failure performs
a read only. The legacy unkeyed path uses a fresh UUID and has no automatic
replay protection. Require keys for new retryable commands.

## Local verification

After `npm ci` and `npm run build`, run these commands at the repository root.

```sh
cargo test --locked --manifest-path rust/packages/creator-intake/Cargo.toml
node --test packages/runtime/test/creator-intake.test.mjs
node scripts/verify-creator-intake-rust-parity.mjs
```

The last command runs both ignored comparisons using a temporary SQLite
database and the built runtime. It compares results, preparation counts and
persisted records after each operation. Only storage-generated timestamps
are normalized. Four additional transactions compare the original retained
writer with the Rust codec, including a multi-byte string split across chunks.
The Rust fixture checks the transaction protocol and fault
handling. Each concrete storage adapter needs its own concurrency tests.
