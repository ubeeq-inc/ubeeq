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

## Required publishing destinations

An authorized `Scope` can join a Work to its direct collection memberships
with `required_destinations`. Supply the current local organization, the
host's native destination and each matching collection and membership in
display order. The host must verify the current cell and actor and read
all pages, including unpublished and archived states.

Use `publishing` with the complete publication and intent inventory.
`capture` omits the supplied inherited choices when exporting a preset.
`removal_conflicts` reports the collection titles affected by a change
to a single copy or the entire account. Preserve disabled records so a
subsequent read cannot silently select a remote publication again.

`stage` returns no work when the required choices already exist. Otherwise,
authorize every resulting choice, including the current connections.
For each gallery choice, supply the complete staged account inventory
from the provider planner and the IDs of any unchanged busy copies.
`finish` keeps the earliest status and schedule for each account, checks
that all required galleries are covered, and returns proposed intent writes.
It expects stable, unique IDs from the host. Preserve unchanged records.

For an authorized change to a Work, `apply` requires an explicit mode.
`ApplyMode::Add` keeps existing selections and their schedules ahead
of new choices. `ApplyMode::Replace` can remove independent choices,
including when the supplied list is empty. Both modes retain required
destinations from the target Work. An empty replacement is consequential
and must come from a confirmed choice. Provide the reviewed destination
list and the current inherited list separately. Validate times, account
ownership, gallery access and output permissions in the host. Use the
same review and `finish` steps as for inherited choices.

Commit the proposals, any new copies, the original scope and revision
guards, an audit and a receipt atomically. Recheck authority and current
membership when confirming a request. These operations do not authorize
a remote change or enqueue a publication.

## Collection destination validation

`Scope::validate_mapping` checks one proposed destination against the
collection's current Work IDs and the set of competing mappings. Pass
the same unmodified selections, field rules and revisions as the
`CollectionDestinationMapping` contract. The portable records have an
enclosing scope. Explicit tenant or Creator identifiers, when present,
must match that scope.

The validator preserves the public decision order. It checks settings,
membership and field rules before checking gallery ownership, inbound
authority and field conflicts. A disabled mapping still needs valid
settings. A host may present the stable error code and message returned
by `mapping::MappingError`.

Validate the actor, cell, connection and current inventory in the host.
Commit the gallery reservation, membership and competing-mapping checks,
revision change, audit and command receipt atomically. A successful
validation grants no authority to change a remote gallery.

The collection comparison command above checks these decisions against
`validateCollectionMapping` using synthetic inputs.

## Compare membership for review

Call `Scope::plan_destination` with a `plan::Comparison` from the same
authorized snapshot. Supply a fresh plan ID, an enabled mapping, all seven
input revisions, current account capabilities, an observation, ordered
member records and an RFC 3339 clock reading. Each member identifies one
Work and its release state. A selected publication can refine a released
Work. It cannot release an unpublished one.

The result has the public `planCollectionDestination` shape. It distinguishes
proposed remote changes from inbound Work changes. Incomplete, stale or
unresolved inbound observations cannot produce local removals. An exact
inbound comparison can retain a manual review prompt even when both
removal lists are empty. An ambiguous identity, conflicting scope or
inconsistent snapshot returns `invalid_mapping`.

Treat the plan as review evidence. The host must guard all source records
at commit, recheck current permission, revision, observation identity and
expiry before use, and record manual confirmation separately from API
verification. No part of this call queues work or changes membership.
The local comparison command also checks the full plan against the
TypeScript implementation.
