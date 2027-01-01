# DeviantArt metadata contracts

This Rust library accepts local evidence and builds form fields. It can run
offline. The host owns authentication, account and Creator permissions,
visibility, review, persistence, provider calls and reconciliation.

## Public labels and galleries

`public_ai_labels` reads the complete matching deviation record from a supplied
page snapshot. It follows the public TypeScript contract, including quote
escaping, the 5,000 UTF-16 unit object limit and agreement between repeated
observations. Omitted fields remain unknown. A missing or conflicting
observation cannot establish that a label is false. Keep unverified writes
pending until the host can reconcile them.

`gallery::create_form` accepts a folder name, an optional description and an
optional parent. Restricted gallery requests return an error without
constructing a regular folder. `gallery::publication_form` takes the ordered
folder IDs and an explicit Featured choice. A host using TypeScript defaults
can pass an empty list and `true` for its existing Featured-only mode.
These form helpers grant no publishing authority.

## Saved display settings

The `display` module reads local provider responses. `options` reports only
recorded display flags, resolution, maturity level and classification
strings. It checks the root and then the nested submission for each
known spelling. Explicit false survives. Unknown flags stay absent.
These values describe an observation and cannot grant permission to
publish or change a setting.

`description` returns untrusted text that can contain markup. Escape it
before display. `preview_candidate` selects the first thumbnail source,
then the preview or content source when earlier fields are missing.
Apply access and URL policy before display. Reject an unsafe result
without fetching it or substituting an original file.

`review::merge_settings` accepts a prior local metadata object and a fresh
raw observation. It replaces only recognized settings with consistent
evidence, clears stale aliases of those settings and preserves unrelated
local data. Passing an empty object as the prior value returns just the
observed settings. Use the fresh observation for comparisons. A merged
record may still contain older values for unobserved fields.

## Defaults and reviews

The `defaults` module separates saved preferences, explicit group selection
and proposed edits. Tag normalization retains the spelling of the first
occurrence. The host supplies any account-specific omission evidence.
A saved preset can retain inactive maturity categories. Filling missing
labels preserves explicit false values. Replacing labels affects only the
reviewed groups. A malformed prior value in a change returns a safe error
so a review cannot echo arbitrary provider data.

The host should bind each review to the exact account and draft revisions,
recheck authority at execution and reconcile any uncertain write before
submitting again. A changed preference does not update an existing draft.

## Publishing preferences

Use `preset::normalize` for a full editor replacement. Supply the editor's
Featured default. The function validates gallery placement and keeps only
supported provider fields. File selection and title generation remain with
the host. A missing publishing target means `draft`. Only an explicit
`published` preserves a published preference. A present but unknown target
is an error. This corrects older editors that silently selected publishing.

For a partial edit, use `preset::target` on the stored object before applying
the requested fields. Preserve an explicit target and initialize a missing
one to draft. A full replacement has the historical editor's tag trimming
and case-sensitive ordering. It caps tags at 64 UTF-16 units without
splitting a Unicode character. Use `defaults::normalize_tags` for the
separate strict tags command. Saving any preference must leave existing
drafts, uploads and audience notifications alone.

## Comparing observed metadata

Use `review::fields` to compare an explicit edit with a freshly read
deviation. The host must first bind the response to the authorized account,
remote object and reviewed source. A field has one of four outcomes.

- `matches` means the requested value agrees with the observation.
- `differs` means a known observation disagrees.
- `unknown` means the provider omitted the evidence, supplied a malformed
  value or returned conflicting aliases. A successful read alone cannot
  verify an AI label, download choice or other setting.
- `inactive` applies to the maturity level and classification when the
  request explicitly turns the mature label off.

`description::title` normalizes Unicode composition and whitespace.
`description::plain_text` projects the supported editor markup into
the plain description transport. It preserves paragraph and list breaks,
image alternatives and labelled link targets. Keep the source document
separately. The comparison text can include private URLs or angle brackets.
Treat it as untrusted and keep it out of logs. The input budget is
1,048,576 UTF-16 units. Parsing also enforces a 50,000 node limit and
a maximum depth of 128 for each tree walk.

For `collectionExternalIds`, `fields` always reports `unknown`. Replace
that result with the checks from `review::galleries` after checking every
old and requested gallery independently. Report absence only after reading
all the relevant pages. Supply no observation for an incomplete read.
An omitted or contradictory observation remains unknown. The caller must
also check identity, visibility, policy and write evidence before declaring
an operation complete. A difference never authorizes another write.

## Ordering selected gallery members

`order::plan` validates up to 500 ordered publication entries (at most
100 gallery IDs and 100 dependency IDs per entry) against a consistent
`Inventory`. Use a trusted `Scope` and a JSON request containing
`externalAccountId`, `requestId`, `entries` and optional boolean
`includeFeatured`. Each entry supplies `workId`, `publicationId`,
`galleryIds` and optional `dependencyJobIds`. Unknown fields, ambiguous
identifiers and missing dependencies fail closed. Repeated gallery IDs
within one entry count once. A gallery needs at least two entries.
Featured is opt-in. The stable per-gallery job ID uses the original
tenant, account, request and gallery tuple. Bind the entire review to
the actor and request ID in storage before making any jobs runnable.

The host must verify the current grant, permissions, holds, cell, leases
and job identity at dispatch and before every move. Supply fresh records to
`order::readiness`, including the selected publications' remote links and
all relevant writes and prior orders. A missing prerequisite blocks the
order. An active prerequisite defers it. Never resubmit an artwork to
resolve an ordering issue.

1. Start a `Checkpoint` with the ready IDs or resume the authenticated
   version-two checkpoint of the same job. Reject stale or malformed
   evidence. Never restart a failed resume as a new order.
2. Follow `next_action`. For a read, give `page` the fresh, complete page
   for that cursor with its next cursor. Preserve the same page boundaries.
   The scan verifies the entire page-aligned prefix through the last
   selected item, including unrelated items. It stops at 50,000 members,
   96 KiB of cursor history or 300,000 serialized checkpoint bytes.
3. For a move, call `begin_move` and durably save the returned `Attempt`
   under the current lease **before** making the request. Use only the
   deviation and zero-based destination returned by `movement`. Advance
   via `accepted` only on confirmed acceptance and save that checkpoint
   before any further move. Stop on an ambiguous save.
4. A lost reply permits only readback on resume. A match verifies the
   order without inventing an acceptance receipt. A mismatch requires
   reconciliation. Keep the last durable evidence on every error.
   `Verified` counts confirmed moves only.

The planner moves only selected IDs. It accounts for the unselected
items that must precede each member, avoiding repeated shifts in dense
galleries. A fresh plan needs at most two moves per selected item.
Resumed older plans retain their original three-per-member ceiling.
`ordered_gallery` computes the expected final order from a complete
local inventory for comparison. This library contains no transport,
credential handling or scheduler.

## Gallery request and response contracts

Use `order::wire::PageRequest` on a read step with the current verified
folder and account username. Send one authenticated GET to its fixed API
URL with a new cache discriminator and `Cache-Control: no-cache`. Keep
redirects off and bound response bytes, time and retries in the host.
`observe` accepts a complete page of at most 24 members. The next offset
must account for every position, including members outside the selection.
A malformed member, ambiguous page or gap stops the operation.

Pass an `Attempt` to `order::wire::MoveRequest` with the same folder.
Store `checkpoint()` under the current lease before sending the
URL-encoded form once. Disable automatic retries and redirects. Only
an explicit, consistent HTTP 200 success advances the saved model.
Call `confirm` with the bounded response, persist the resulting checkpoint
and verify the final order with fresh pages. A timeout, malformed reply
or lost checkpoint commit leaves an unsafe attempt. Recheck that evidence
before considering another move. Never log the URL, request or response.

## Moving a published deviation

Use `placement::AccessReview` with the source and all resulting galleries.
Each entry needs the reviewed gallery ID and access type. Read the current
account's folder catalogue in pages of at most 50 top-level folders. Pass
each response to `observe`. Only a completed traversal proves the reviewed
access types. A duplicate folder, ambiguous ancestry, unavailable audience,
changed restriction or incomplete traversal blocks the operation.

Call `placement::verify_membership` before a change with the original list
and after submission with the intended list. Supply the fresh, unmerged
summary and corresponding metadata row. At least one complete list must
be present and every supplied list must agree. A single folder ID, a
cached list or a partial observation cannot establish a complete match.
This check excludes changes involving Featured placement.

The host verifies the provider identity, author, publication, authority
and freshness at each step. Record the reviewed audiences and the full
selection in the durable job. Preserve the submission checkpoint across
interruptions. An uncertain write only permits readback and reconciliation.

## Changing a gallery cover or position

`gallery::presentation::Request` constructs the two fixed folder updates.
Use the stored folder identity and a reviewed position or the deviation UUID
of an authorized cover. A Sta.sh item number cannot replace that UUID.
`Upload::observe` preserves the exact decimal item number even when a
separate read is needed to find the UUID. Verify the remote owner on readback.

Recheck authority, reserve each write durably, then send its form once with
the authorized session. Disable transport retries and redirects. Persist the
receipt before proceeding. After a lost reply or an unsuccessful `confirm`,
require reconciliation and keep the earlier evidence. Provider acceptance
does not establish the current public visibility of a gallery.

## Local checks

Run from the repository root after `npm ci` and `npm run build`.

```sh
manifest=rust/integrations/deviantart-metadata/Cargo.toml
cargo fetch --locked --manifest-path "$manifest"
cargo fmt --check --manifest-path "$manifest"
cargo test --locked --offline --manifest-path "$manifest"
cargo clippy --locked --offline --all-targets --manifest-path "$manifest" -- -D warnings
node scripts/verify-deviantart-metadata-rust.mjs
```

The comparison script checks synthetic page observations, gallery errors,
form encoding and capability flags against `@ubeeq/integrations`. Rust
contract tests cover preferences, observed edits, galleries and text separately. No
test needs a provider account or a live page.
