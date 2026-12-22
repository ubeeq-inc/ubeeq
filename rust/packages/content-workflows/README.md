# Content workflow reads and draft commands

This Rust library reads version 1 content workflow drafts, reusable presets
and their complete version history. It implements the editor projections and
portable export contract without networking, storage or a JavaScript runtime.

The host must authenticate the caller, select one tenant, Creator and cell,
and authorize the read. Check physical record keys and scope before calling
`Scope::new`. Keep settings and authoring data private and recheck authority
before sending a response. Some records such as presets carry no tenant
field, so only the host can identify their partition.

Restored version 1 drafts can omit `title`, `checkpoint` or both. Listing,
opening and re-exporting those drafts preserves each omission. A supplied
title or checkpoint must still be a string. The draft needs a valid schema,
identity, entry intent, revision, state and update time as before.

- `workflows` returns the editor's summaries in reverse update order, with
  stable ties. Use canonical UTC timestamps and supply rows in storage order.
- `workflow` reads one private draft and suggests grouping and preview pairs.
  A suggestion never links assets, grants access or triggers publication.
- `presets` accepts the current preset partition or, with an ID, the version
  partition. Revisions are sorted numerically for history requests.
- `export` needs the entire version partition in storage order. It drops
  cancelled drafts, review and actor authority, delivery bindings, release
  times, follow-ups, defaults and offer references. Restore requires fresh
  validation and binding. The archive still includes private authored content.

Inputs are persisted workflow documents validated on admission. This library
does not authorize restores or validate arbitrary incoming editor patches.
Schema mismatches and invalid projections fail without echoing the input.
Do not store credentials or storage capabilities in author-controlled fields.

## Conditional draft commands

Use `commands::Command::parse` with the resolved workflow ID, action and
original command body. Call `plan` with one current, authorized snapshot
and a UTC timestamp. It supports cancellation, applying a preset and
applying a reviewed preset. The last action requires an explicit version.
Missing fields stay distinct from JSON null in the legacy operation digest.
Latest writes retain 100 operation IDs and invalidate the old review.

The host must check current access on each attempt, including replays.
Use the tenant, Creator, cell and operation ID to read the existing receipt.
For a fresh apply, supply the current preset partition and each referenced
Work's media when the draft has no original intake objects. A confirmed
missing Work is a `None` entry. Never substitute a missing entry on failure.
Supply only records validated at ingestion. These commands select stored
settings. They do not accept new post bodies, templates, or schedule input.

Commit the draft and absent receipt together with conditions on the prior
draft, policy, authority and all inputs used to select the preset. On a
conflict or unknown commit outcome read current state and repeat the same
command. Replays return the prior projection with no update. Return only
`Plan.response` after a successful commit or verified replay. The host
owns durable state, audit evidence and any notification. Applying a preset
does not grant delivery or publication rights.

## Refreshing Work and collection references

Use `Command::refresh` with the workflow ID and original operation body.
After authorizing the caller, read the receipt first. For a new edit,
call `dependencies` with the saved draft and current collection authority.
Supply one guarded profile in `References` per typed key. For
`RevisionAndOrder` include the effective list of Work or asset IDs in
storage order, even when empty. A confirmed absence is an explicit
`None`. Stop on read failure or a partial list.

Call `plan_refresh` with that snapshot. For replay, supply only the
receipt and current authority. The host must recheck collection management
rights even when the original receipt exists. This additional check
prevents access to prior membership order after a role change.

The edit refreshes every draft reference, reopens hierarchy and ordering
changes, appends unique pending additions to the current order, clears
derived representation IDs and invalidates the prior review. It preserves
recipe source versions. Guard every referenced profile, ordered source,
membership generation and permission in the same transaction as the draft
and receipt. The edit changes no Work, membership or published content.

## Capture and revise presets

Use `commands::presets::PresetCommand` for a new preset from a saved draft
or a revision of a current preset. Capture checks the draft revision.
Revision checks the preset revision and, for replacement settings, the
source draft revision. Both return reusable settings. Concrete offer IDs,
absolute schedules and managed preview selections do not carry over.
The next use requires a fresh selection. Templates, including per-destination
overrides, cannot retain links or media tied to a specific subject.

Authorize the current actor in the requested cell, tenant and Creator before
reading the receipt. A matching receipt needs no new ID or source reads.
For a new edit, load the complete current preset catalogue under a guarded
generation and the requested saved draft, if any. Supply only records that
passed the host's normal content and template validation. The editor never
accepts raw replacement settings from a patch.

For capture, supply a fresh opaque ID. If there are no original objects,
load the media for every saved Work. If explicit metadata is absent and
there is a saved Work, resolve the first Work's current setup under the
same authority. Pass a `WorkSetup` with `settings: None` only for a
confirmed missing Work. Stop on unavailable or partial reads.

Each entry of `PresetUpdate::versions` needs an insert-only history record
keyed by preset ID and revision and a conditional replacement of its
current row. Write all matching default demotions and the requested
version, fresh catalogue generation, receipt and audit together. Check
the original generation, source draft, Work inputs, permission and
previous row revisions in that transaction. A collision requires a
fresh read. Return only the response projection after a successful
commit or verified replay. The draft and published Works are unchanged.

## Start a preparation

Use `commands::begin::Begin::parse` with the authenticated actor and the
request body. Recheck Creator access and call `target` with current collection
management permission before resolving a Work or collection. Supply a scoped
receipt to `plan` first if one exists. An exact replay returns the original
draft without rereading the subject or writing again. A lost management role
blocks collection replay.

For a fresh start, supply a host-generated draft ID, UTC time, defaults and
the current subject in `Start`. Include the complete authorized set of
previous drafts for that subject, in stable storage order. Preserve the latest
completed preparation's settings, preset and previews, dropping its release
time. Resolve direct collection order separately from effective membership.
The host supplies scoped, ordered Work assets with their attachments.

Atomically insert the draft and operation receipt. Condition the transaction
on current access, the source records and the observed catalogue generations,
including absence and membership reads. On a conflict reload the receipt
before retrying. Return the projected response only after commit.

Reject unexpected entry or target fields, malformed media descriptions and
drafts over 180,000 encoded bytes before saving. Media substitutions accept
only supported announcement variables. Validation errors omit the original
expression. Empty managed selections remain valid for work in progress.

## Attach content and complete uploads

Use `commands::objects::ObjectCommand` with an authenticated draft ID,
the original JSON body and, for completion, the staged object ID. Resolve
`dependencies` in the authorized home cell. Check current collection
management permission even on receipt replay. Supply a missing asset as
an explicit empty lookup. Stop on a failed read.

For an original, call `check_original` on the scoped file before opening
storage. Enforce the private Creator and file prefix, the configured size
limit and the exact byte count. Compute lowercase SHA-256 over the immutable
original in bounded chunks. Re-read the file after inspection. Pass both
observations and the digest in `InspectedOriginal`. Never use a storage key,
checksum or completion file ID from the editor.

The plan normalizes authored blocks and checks referenced assets. It also
preserves staged preview targets and uses a stable object identity on
append. Commit the draft, receipt and audit together, conditioned on the
original draft revision, access and every observed dependency. Return only
the projection. A replay has no write. The host controls storage and upload grants.

## Stage an original

Parse `commands::objects::stage::Stage` with the authorized workflow
ID and request. Resolve `upload().work_id()` in the same tenant,
Creator and home cell. Pass the current draft, operation receipt,
pending file and any linked Work to `plan`. Supply an authorized
private Creator prefix ending in a slash and the host's byte limit.
The library derives both identities and builds the pending original
from accepted fields only. The editor cannot set the storage key,
owner, sharing flags or file ID.

For an update, condition on current access, the draft revision, the
linked Work and absence of the file and receipt. Commit the pending
file, file audit, draft, preparation audit and receipt atomically.
A matching replay returns the same projection without an update.
Recheck permission, the linked Work and the exact pending original
before issuing a short-lived upload grant. Refuse to refresh a grant
if the file has changed, disappeared or completed. Store no upload
URL, headers or grant in the draft, audit or receipt.

## Revise a draft

Use `commands::revise::Revise` with the current editor's scope,
the workflow ID and a request containing `expectedRevision`,
`operationId` and `patch`. Supported fields cover the title,
arrangement, confirmation, checkpoint, settings, object roles,
order, child collections and pending component changes. A revision
can select only existing references or staged additions. Removed
components lose their captions and alternative text. A removed primary
falls back to the first remaining component.

Derive the management permission from live membership and check it
again on replay for collection selection. Condition the transaction
on that membership, the current draft and the absence of a receipt.
Commit the new draft, receipt and audit together. Return the projection
and leave the current draft untouched on replay. An edit clears the
previous review. No edit publishes a Work or changes an original.

## Accept a private draft save

Use `commands::save::Save::parse` with the workflow ID and the original
request. Resolve the receipt first. For a new request call `dependencies`,
load all referenced profiles at their observed revisions and provide
the scoped preset list and host default settings. Use a consistent
partition generation. A missing record differs from a failed read.

Commit the proposed draft, insert-only receipt, optional operation
and audit together. Guard the observed generation, draft, actor, role,
Creator, tenant, cell and holds. A replay has no write at this stage.
The host still checks authority before every read or write.

- `Decision::Incomplete` returns the editor projection. No child
  operation exists.
- `Decision::Accepted` preserves the original snapshot under the save
  identity. Keep it private. After commit, resume only this operation,
  checking its durable state and its child receipts before each step.
  The HTTP save response must wait for completion. Acceptance alone
  creates no Work, asset, Collection, release or notification.

## Resume private Work assembly

Load the operation, current draft and every receipt at
`Accepted::child_ids` inside the same authorized partition. Call
`Accepted::next` with the latest collection management permission.
The planner reconstructs progress from a contiguous prefix of receipts.
Stop if a receipt disagrees with the draft or a read failed. Never
guess whether a child ran after a lost response.

- For a child with a reference, call `link` with the current scoped
  profile and revision. No new Work or asset is necessary.
- For new content, resolve `work_id` and `file_ids`. Supply current
  canonical assets in order, the other Works’ occupied aliases and
  trusted private storage prefixes ending in a slash. Include every
  source, using `None` only for a confirmed miss. The metadata adapter
  may project descriptive fields and add safety declarations. It must
  preserve earlier affirmative declarations and Work identity.
- Commit the draft, insert-only child receipt, optional Work change,
  ordered attachments, original compatibility projections and audit
  together. Guard the draft, pending operation, access, holds, Work
  revision, aliases, asset order and sources. A rejected condition
  requires fresh reads. Keep private keys and stored metadata internal.
- Repeat from durable state until `Step::Assembled`. This returns the
  ordered IDs for the final transaction, including repeated Work IDs
  or pending intake IDs when editing an existing Work. The parent
  still needs completion. No child publishes content.

## Complete or replay a save

For an explicit resume, supply the scoped draft and the complete
operation list to `commands::save::resume`. Resolve the original
command and receipt with the current caller’s authority. An ambiguous
operation or failed read requires reconciliation. With no pending save,
return only the current editor projection.

Read `Accepted::completion_id` before continuing. If a final receipt
exists, call `replay_completion` with the original operation, current
management permission and all child receipts. Return the verified
projection without writing to the draft. A later edit remains intact.

Once all children are assembled, load `Assembled::dependencies` at
their recorded revisions. If `Accepted::collection_id` is present, also
resolve the scoped organization state, profile and aliases. Call
`Assembled::complete` and commit the following in one transaction.

- Check the still-pending operation, draft, receipt set, unit versions
  and current tenant, Creator, cell, role and hold conditions.
- For a collection, guard organization and collection revisions, slug
  availability and membership before saving the proposed profile and
  ordered members. Carry forward publication history and existing
  organization state. New collections start private.
- Persist the returned draft, completed operation, insert-only completion
  receipt and host audit together. Return only `response` after commit.
  On a lost reply, read the receipt again before doing further work.

Completing a save returns to review. A proposed edit to an existing
target remains pending until the separate approval and apply commands.

## Local checks

Use Node 22.5 or newer and a Rust 2024 toolchain from the repository root.

```sh
npm ci
npm run build
cargo test --locked --manifest-path rust/packages/content-workflows/Cargo.toml
node scripts/verify-content-workflows-rust-parity.mjs
```

The comparison uses synthetic records and the original TypeScript workflow
service. No provider, data store or credentials are required.
