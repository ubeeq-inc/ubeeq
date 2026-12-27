# Creator collection commands

This unpublished Rust library implements the storage-independent rules for
compatibility records in `CreatorCollectionService`. A host provides scoped
rows and commits the proposed changes. This library performs no I/O and
requires no running JavaScript service.

## Contract

- Derive the tenant, Creator, cell and actor from trusted host state. Call
  `Scope::authorize` with the decision for the specific operation. Check
  the actor again at commit. Keep a scope within one request and one cell.
- Use `get` for a direct lookup. Apply `visible` before joining ordered
  memberships in lists. Recovery views must opt in to deleted records.
- For `create` and `update`, provide a complete normalized record. The
  caller owns title limits, timestamps, draft defaults and slug policy.
  Preserved aliases come from the previous record. Discard caller-supplied
  replacement history. Check any cover against a current private asset.
- A snapshot can detect a conflicting alias early. Both slug modes require
  a conditional reservation of all applicable aliases when writing. Never
  infer uniqueness from a secondary index alone.
- Pass complete Work records from the selected cell to `replace`. Only
  write the ordered membership rows. The returned view includes joined
  Work IDs for the caller. An empty selection removes every membership.
- `remove` proposes a tombstone. Preserve history, bytes and usage
  evidence. A host must check lifecycle restrictions such as existing
  publications before it requests removal.

The host must also enforce revision, status and expected-order checks
when its adapter supports those contracts. Guard ownership, authority,
assets, Works and previous state in the same transaction as the change
and audit. Resolve an uncertain commit using a durable receipt before
retrying. Do not use these compatibility commands to bypass a revisioned
management flow.

## Inherited Work fields

Use `Scope::member` with the collection, its membership row and the Work
from the same authorized snapshot. This does not grant write access. A host
must enforce its own lifecycle restrictions and obtain explicit confirmation
of the reviewed changes.

- `Member::skip` identifies Works that need no further account or publication
  reads. Check `missing_destinations` against the complete intent and
  publication history. Keep disabled choices and import origins. The host
  filters the remaining references by current eligibility and permissions.
- `Member::apply` takes the Work's current projected metadata, including
  account and publication overrides. Validate the saved settings before use.
  Only vacant fields or unchanged values supplied by this collection can
  inherit. Ratings and AI disclosures require an exact match to their last
  applied classifications. A change retains existing disclosure sources.
  Set `adding_destinations` only for new choices in this same transaction.
- `Member::release` removes the source binding while retaining the values.
  Neither command schedules delivery. A skipped Work has no write.

Keep the field order from `defaults::FIELDS` in reviews. A host must reload
the records, verify the reviewed fields, destinations and revisions, and
commit the entire change with the organization revision, audit and durable
receipt. Fence membership, account access, missing as well as present
destination choices, and prior versions. A stale review requires a new
preview. Never use a preview as authority.

These optional commands consume the existing Work fields and add no
required storage keys. Hosts that use only the collection library operations
above require no changes.

## Local verification

After `npm ci` and `npm run build --workspace @ubeeq/core`, run

```sh
cargo fetch --locked --manifest-path rust/packages/creator-collections/Cargo.toml
cargo test --locked --offline --manifest-path rust/packages/creator-collections/Cargo.toml
node scripts/verify-creator-collections-rust-parity.mjs
```

The differential test checks six operations against the original service.
It compares the adapter proposals, responses and errors on synthetic data.
It does not exercise a particular HTTP host or database.
