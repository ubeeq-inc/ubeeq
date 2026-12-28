# Collection release readiness

This library implements the public core collection release readiness rules
for Rust workers. It reads values supplied by the caller. It does no network
access, persistence, authentication or publishing.

Call `evaluate` with a release ID, its immutable requirement list, current
observations, the readiness rule, scoped link dependencies and the observation
cutoff. `instant` accepts a timestamp with an explicit offset. `destination_key`
encodes the ordered provider, account, connection, target and post type tuple.
`Readiness::to_json` returns the same fields and hold order as
`evaluateCollectionReleaseReadiness`.

Only the caller can establish which tenant, Creator, cell and actor own a
release. Re-read authoritative publication records and apply those checks
before evaluating. A queue success, a previous readiness result or a client
claim cannot serve as a publication observation. Save changes conditionally
against the same records, authority, lease and release revision. Readiness
alone never permits delivery.

Each confirmed result needs an exact copy, revision, placement, audience
and observed publication time. A link can require extra copies. Work counts
include every selected work once, and a work is confirmed only when every
required copy is confirmed. Missing link destinations remain visible as
holds. Two observations for the same result in this release resolve neither
copy. An invalid frozen manifest returns `InvalidInput` before any progress
is reported.

## Building observations

Use `observations::Copy::new` with a scoped requirement and one timestamp
for the whole read. The caller supplies trusted tenant, Creator, collection
and release identifiers, and must authorize the sources in the issuing cell.
Resolve visibility, holds, source availability and effective collection
membership before supplying a placement. Check the connection, installation
and collection binding before supplying a gallery or forum delivery.

Use `native_work`, `native_collection` or `gallery` for each copy, then
`forum` with the full requirement list and those observations. A summary
depends on independent confirmation of the same Work. Ambiguous deliveries
remain unknown. A gallery needs evidence of membership in the exact folder.
Destination fields are projected to five identifiers and links must pass
the durable URL check. Use `unconfirmed` for a known pending, failed,
unsupported or uncertain outcome. Propagate read failures and invalid
inputs to the caller. A single observation cannot establish readiness.
Pass the entire set to `evaluate` to check duplicates, timing and links.

### Website galleries

Use `website` only after checking the actor's current website editing
authority, the contributing Creator and the target selected by the live
gallery. Supply one consistent, workspace-scoped chain from the serving
target through the deployment attempt, intent, plan and frozen snapshot.
Resolve the snapshot by its stored reference. Omit a missing document and
any records reachable only through that document. Reject an incomplete
read. Changes in the editable website cannot confirm a publication.

Readiness requires a publicly verified deployment, an exact Work revision
and gallery membership in the deployed snapshot, and a durable URL.
Snapshots and hosting configuration stay with the caller. The library
does no hosting or network operations.

## First delivery plans

Use `plans::create` for reviewed authoring inputs and `plans::evaluate`
for current publication, hold and schedule evidence. Bind every lookup to
the verified tenant, Creator and home cell. The host supplies the active
actor and policy. Keep plan revision and destination generation separate.

`reserve` records a stable identity. Only `complete`, committed with the
matching authoring record, makes that identity visible to `logical_row`.
For a lost reply, read the current revision before repeating the command.
`replace_unsent` requires all pending steps together. Retain the returned
tombstones in the same commit. Reconcile uncertain results before retrying.

Run `check_send` inside a conditional claim against the stored plan and step
with current permission, policy, source and link checks. Never accept these
flags from an HTTP body. The caller must commit the claim and persist an
attempt before contacting a provider. `aggregate` reports the logical
delivery state. Preserve individual receipts and visibility separately,
especially for a provider draft.

These functions consume domain JSON from the core announcement plan
contract. They preserve unknown plan fields for existing readers. Creation
rejects injected reservations, schedules and release evidence. Revision and
generation increments stop at the largest safe integer. Commit proposals
with conditional writes, an audit and any required outbox records.

## Delivery history

Use `plans::history::History::new(tenant, creator, plan, limit, cursor)`
after verifying access and the home cell. The default page size is 50,
with a valid range of 1 to 100. A cursor binds to the tenant, Creator,
plan, size and version. It does not authenticate a reader.

Call `observe` first for the deliveries referenced by current steps, then
for the delivery identities in verified activity snapshots. The last
observation of a delivery sets its sort time. The descending order uses
UTF-16 comparisons of the creation timestamp followed by a colon and the
delivery ID. Preserve the original timestamp spelling across reads.

Use `page().ids()` to load scoped records in order. Pass one element per
ID to `Page::render`. Use `None` for a confirmed missing delivery and
propagate temporary storage failures. Missing deliveries count toward the
page boundary and total. An empty page can have a continuation cursor.
Only an allowlist of fields and durable remote links can reach the output.
Recheck authority and source revisions before returning the result.

## Saved plans

Before backfilling a row, call `plans::preferences::validate_projection_source`
with the tenant, Creator, plan ID and revision from the trusted record, and
the saved plan payload. A valid result allows the host to propose the next
revision. Both revisions must advance together in a conditional transaction.
Recheck access and the source before returning the page. An invalid plan
must leave its row, revision and page marker unchanged.

Use `plans::preferences::validate` to check both triggers independently
of the record. It checks disabled triggers too. A saved local time must
resolve to the supplied instant. Skipped times are invalid. A repeated
time needs an occurrence or matching offset. Install IANA zoneinfo data
for the scheduling zones on the host. Missing zones fail validation.
Template failures use fixed messages to avoid echoing saved input.
Validation grants no delivery permission.

## Inherited announcement preferences

Use `plans::preferences::defaults(time_zone)` when a Creator has no saved
settings. Both triggers start disabled. `plans::preferences::resolve(input)`
accepts a Creator revision and settings plus optional collection and
release revisions with patches. Supply positive safe integer revisions.
A release overrides the collection, which overrides the Creator. A
non-null group replaces the entire prior group. Null inherits it.
Use `plans::preferences::validate_schedule` to check timing and late rules
for one destination independently of an entire trigger.
The result of resolution contains the effective settings, each group's source and the
contributing revisions. Both final triggers must validate.

Unknown groups fail validation. An error can name a short identifier.
Other keys receive a fixed error so control characters and large values
stay out of diagnostics. A host must bind the records to the same scope
and check permissions, current revisions and destination availability
before saving. Resolving preferences performs no writes or delivery.

## Destination candidates

`observations::Destinations` accepts a tenant, Creator and collection from
the current authorized cell. Supply the native provider name or records
for an enabled gallery mapping, a channel or a named website gallery.
`Destination::from_binding` accepts an existing selection. Only the five
identity fields and the original tuple key are retained from a binding.
A recognized gallery can also supply a canonical public URL. Folder IDs
alone cannot identify a public gallery number.

The host must verify the current role, site edit access, account assignment,
installation and product capabilities before projecting any choices.
A missing account can preserve a mapping for repair. A candidate cannot
authorize delivery or satisfy a release requirement. No operation looks up
credentials or contacts a provider.

## Cancellation and release evidence

Call `plans::cancel` with the stored revision and trusted time to close a
plan to new send claims. The caller applies destination updates and retains
previous sends and any in-flight work for reconciliation.

Use `exposure::initialize` only when a collection has no stored baseline.
Capture and observe the complete historical inventory at one instant
under release ID `baseline`. A historical collection with incomplete
proof retains its confirmed evidence but stays uninitialized. Resolve
competing evidence for one Work, destination and content revision before
initialization. Otherwise the next exposure record could not retain a
unique first proof.

Use `exposure::reserve` with the expected baseline revision and ordered,
unique Work IDs. Include component revisions for versioned Work subjects.
An existing reservation replays with its original scope. The first release
blocks every other claim until it settles. Overlapping additions wait for
all blocking reservations. A `noop` or `waiting` outcome does not advance
the baseline. Persist a new reservation with the release before dispatch.

Use `exposure::record` for the final observations before releasing an
outstanding claim with `exposure::finish`. Recording a confirmed copy
retains its first evidence reference, including when other copies have
failed. Finishing a reservation preserves that history and every unrelated
claim. Replaying either operation against the resulting revision is safe.
The helpers reject duplicate reservation identities for the selected
release, duplicate evidence keys on record and unsafe revision increments.

The caller verifies scope, holds ambiguous outcomes for reconciliation
and conditionally persists the new baseline with the release, plan,
delivery guards and audit. No helper sends, revokes or deletes content.

## Release manifest generations

`manifest::prepare` accepts the existing release scope, generation and
requirement array. It returns the same reference and ordered chunks as the
persistence package. Each chunk holds up to 100 results and 240 KiB of
UTF-8 JSON including its checksum. Supply smaller positive limits with
`maximumChunkResults` and `maximumChunkBytes` (at least 1 KiB).
Use `ubeeq_runtime_contracts::identity::canonical_json` for byte-bounded
storage when extension fields contain numbers. Use only plain JSON and
numbers representable in ECMAScript.

Stage immutable parts under the full tenant, Creator, collection, release
and generation. A host must verify current authority in the serving cell,
then conditionally activate the reference alongside its release record.
`manifest::read` takes that trusted scope and reference plus the collected
chunks in any order. It checks their identities, sequence, size, digests,
total result count and exact publication copies before returning any rows.
An empty generation is representable. It establishes no publication evidence.

## Capturing collection requirements

Use `capture::Scope::capture` with one authorized tenant, Creator and
collection. Pass unique Works in selection order, their scoped publication
copies, organization settings and the account, forum and website records
resolved by the host. Recheck every link and cell boundary before persisting
a manifest. An unavailable store is an error. An absent optional adapter
can be omitted only when the host has explicitly disabled it.

`Mode::Current` follows the selected Work revisions. `Mode::Baseline`
uses the live native revision, known gallery placement and verified active
website snapshot. Both modes keep forum copies optional. Observe the
result before counting it as published. Repeated identical results
collapse to one stable entry, while conflicting evidence under the same
result ID invalidates the capture.

Missing native publications appear in `missing_native` with deterministic
IDs. Capture never creates a publication. A host needing a new copy must
separately authorize and conditionally persist a private draft, then
recapture. An editor must never treat a placeholder as a live publication.

## Verification

Run the following from the repository root using Node 22.5 or newer and
the repository Rust toolchain. The comparison script uses the local core
package as its reference and passes synthetic inputs to the Rust example.

```sh
npm ci
npm run build
cargo test --locked --manifest-path rust/packages/collection-release/Cargo.toml
node scripts/verify-collection-release-rust-parity.mjs
node scripts/verify-release-manifest-rust-parity.mjs
node scripts/verify-announcement-plans-rust-parity.mjs
```

## Review an explicit publication selection

After authorizing the actor and checking current membership, call
`capture::Scope::propose` with the original organization, collection and
request. Use the proposed collection and organization with
`capture::Scope::review`. Resolve the original inventory separately
before calculating first exposure. These functions only construct values.
The caller must guard both original revisions, current authority and
every source at confirmation.

Omitting `selectedDestinations` keeps normal capture requirements. An
empty selection makes every captured result optional. Unselected copies
remain available to readiness checks that depend on a link. Resolve each
website by its complete authorized destination, including the site,
hosting target and gallery. Supply only the current Creator's resolved
forums. An unsupported adapter can leave a required result pending.
It never grants permission to contact that provider.

A dispatch must name the reviewed Works and supply unique row keys.
Require an explicit native visibility and route field metadata choices
through the Work editor. A website review must name the matching
workspace, site and exact set of publication IDs. Reject unselected
copies and duplicate dispatch owners. Recheck the current policy, saved
review, rights and publication revisions in the worker before a write.
The library performs no external effects.

## Resume reviewed publication

Use `capture::Scope::next_source` with the current authorized collection,
the active release, its pending dispatch, and the operation list and
manifest read from their immutable references. It checks the release
claim, operation digest, manifest, and selected destinations. Verify the
current actor, tenant, cell, collection membership, publication history,
content permissions and media policy before each effect. Use
`Step::verify_works` with the complete set of Works for this step. For a
website also call `Step::verify_site` with the independently authorized
plan and its current hosting targets. Check expiry at the time of use.

Each native step covers one Work and preserves its reviewed publication
identity and visibility. A website step binds the whole saved plan.
Store the returned `next` only in the same conditional transaction as
the publication or a durable, deduplicated handoff. Guard the current
dispatch revision, claim, lease and reads. Recover a lost acknowledgement
by reading the current dispatch and effect receipt. A handoff alone
cannot satisfy delivery evidence.

A multi-Work native operation uses the optional positive `workCursor`
within the current operation. It disappears when `cursor` advances.
Existing operations start at the first Work. Fence older writers before
enabling partial progress. Do not pass in-progress records to a consumer
that only understands whole operations. The separate collection job
adapter remains responsible for whole-collection commands.

Run `cargo test --locked --manifest-path rust/packages/collection-release/Cargo.toml --test dispatch`
for restart, isolation, stale claim, manifest and website binding cases.
