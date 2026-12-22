# Creator content portability

This crate implements the Creator content v1 envelope in
`packages/portability`. Repository snapshots and binary object transfer
use their own formats. An export or successful preflight is never a
restore authorization.

## Export

Use `Export::assemble` after authorizing the tenant, cell and Creator
and checking export policy for every resource. Supply the complete
inventory, including unlinked assets, and a host projector that only
returns portable account fields. Before assembly, reject incomplete
membership lists if the product requires a complete export. The shared
assembler filters memberships to exported Works. It also rejects known
credential fields anywhere inside a projected account. A denylist cannot
replace a host allowlist.

Use the workflow crate's `Scope::export` for private preparation history.
Supply the template, announcement media and scheduling checks used by
the host. The callback sees each draft and preset. If those policies
are unavailable, reject that input. Recheck authority after assembling
the response. Never use a supplied URL, file key or account as an access
grant.

## Inspection and preflight

- `parse` accepts UTF-8 JSON with a 10 MiB limit, 100,000 values and
  depth 64 by default. `parse_with_limits` allows tighter budgets.
  Check identity aliases, per-Work attachments, body and comparison
  references, collections, source files, preparation references,
  publications, intents and account ownership. A shared asset can have
  different attachments. Its other fields must agree.
- `Parsed::ids` lists the IDs in first-seen order for each resource.
  Look for collisions across **all owners** in the target namespace.
  Return only the incoming IDs that collide. A failed read cannot be
  represented as an empty inventory.
- `Parsed::plan` returns counts, ordered conflicts, assets needing
  verification and outstanding checks. The plan always sets
  `executionAuthorized` to false. It never fetches an object, calls a
  provider, reserves a slug or writes a record.
- `slugs` bounds alias lookup separately. `slug_conflicts` reports
  duplicate imports and existing aliases without combining the Work
  and Collection namespaces.
- `restore_fingerprint` binds the input, target and explicit mapping.
  It uses ECMAScript number and array-index ordering with US English
  collation. Distinct keys with equal collation weights are refused
  because a map may have lost their insertion order. Date strings
  without offsets use the reference host's UTC timezone. Use canonical
  timestamps and well-formed Unicode for interchange.

The original manifest is untrusted even after validation. Keep it
private. Do not import credentials, publication approvals, account
authority, storage capabilities or scheduled actions. A writer must
authorize the target, revalidate the plan under revision guards and
commit through an appropriate durable transaction. This library has
no writer.

## Local checks

From the repository root after `npm ci` and `npm run build` run

```sh
cargo test --locked --manifest-path rust/packages/content-workflows/Cargo.toml
cargo test --locked --manifest-path rust/packages/portability/Cargo.toml
node scripts/verify-content-workflows-rust-parity.mjs
node scripts/verify-content-portability-rust-parity.mjs
```

The comparisons use synthetic documents, aliases and collision sets.
They require no provider connections or credentials.
