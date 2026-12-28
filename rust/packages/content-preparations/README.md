# Private drafts and save recovery

This crate resumes a previously accepted save in the same content preparation
journal as the TypeScript runtime. It has no provider, billing, scheduling or
network client. The result is private draft content ready for review.

## Host contract

1. Scan the complete draft and operation rows for the Creator in its home cell.
   Pass the rows to `candidates`. Each result is a lookup hint. The optional
   cursor is only for fairness. Inactive and deleting Creators must be skipped.
2. For each candidate open a fresh conditional transaction. Bind `View` to
   the actual tenant, Creator and cell from trusted configuration. Load the
   complete current cohort or use individually guarded reads, including misses.
   All IDs, files, collection memberships and asset positions are scoped to
   that home. Never accept an inventory or an authorization decision over HTTP.
3. Call `next` with the original draft and save operation IDs and a trusted
   RFC 3339 timestamp. The host must check the saved actor's current edit
   authority in the same read set, including collection management where
   required. Enforce Creator lifecycle, the original object and settings
   validators, unique slugs and the product's metadata policy. Fail if a
   required policy or read is unavailable.
4. Apply the complete ordered `Step::writes` in that transaction. Guard actor
   permissions, file state and every record version. Enforce create-only
   semantics for new Works, assets and receipts. Maintain the original
   collection revision and membership checks, image compatibility records,
   canonical indexes, cohort directory, limits and audit evidence. If any
   operation is unsupported or a guard fails, discard the whole step.
5. Continue under fresh authority until `finished` or the worker's execution
   budget runs out. After a crash or uncertain commit, reread the journal
   before attempting another step. A denied candidate may be skipped to
   allow another authorized candidate to make progress. Return a denial if
   every eligible candidate was denied.

The original save receipt binds the input revision and accepted snapshot.
Child and completion keys use the runtime's canonical JSON fingerprint.
Recovery reconstructs progress from the ordered receipts, including shared
Work revisions, existing references, supporting attachments and nested
collections. A missing earlier receipt, changed content, wrong identity or
conflicting result stops the command. While a draft is unfinished, recovery
also checks the latest committed revision of every participating Work before
advancing another child or completing the draft. This intentionally tightens
the reference service's receipt replay. A concurrent edit, removal or loss of
draft status on a newly assembled Work requires review. Referenced Works
retain their original publication status rules. A completed replay returns
no writes and permits later edits.
No new persisted format or separate queue is required.

## Private editor commands

`commands::command` plans a guarded transaction for opening, changing,
staging, completing, refreshing, saving or cancelling a private preparation.
Use a server-generated draft ID for a new command. A retry has the same
operation ID and input even when that proposed draft ID differs. Trust
the result of a matching receipt only after reauthorizing the actor.

* Bind `Editor` to the current tenant, Creator, cell and authenticated actor.
  Guard the complete read set, including absent rows and the membership of
  any index used for prior drafts, preset defaults, child groupings,
  direct and resolved Works, and attachment order. Return an error on an
  incomplete read. The planner cannot detect a missing page.
* Validate settings in the host, including announcement templates, timing
  and product policy. Use a verified, immutable original for an inspection.
  Bind it to the source record and digest observed while reading the bytes.
  Reject changed custody, tampering, missing ownership or a checksum mismatch.
* Prepare an upload without writing a row or issuing credentials. Apply
  `InsertSource` with the existing source intake checks, quota and audit
  evidence in the same transaction as the draft and receipt. After commit,
  check current upload eligibility again before issuing a descriptor.
  A replayed source snapshot never authorizes access to the original.
* Execute all effects in order with conditional revisions. Re-read on a
  conflict or unknown commit response. An accepted result starts private
  recovery under the same operation ID. Use the completed result for the
  save response. An incomplete save stays editable.
* `review_save` issues a five-minute private review tied to the current
  revision and draft digest. It grants no publication or schedule authority.
  Pair suggestions do not change file roles or permissions.

The old persisted schema is unchanged. A new consumer needs to implement the
guarded editor and catalogue reads in its own storage adapter. The example
uses a trusted synthetic fixture. The comparison exercises actual service
commands and the resulting ordered writes. It does not exercise signed
storage, release approval, external delivery or any installed HTTP route.

## Private HTTP requests and reusable setups

Use `commands::http::select` on a URL pathname. A miss belongs to another
route. Resolve the session in the host, reject customers and expired sessions
before reading JSON, and bound transport decoding. Pass a query Creator only
for a single Creator value. The resulting request identifies the resource.
Open its home using a verified account and reauthorize the actor there.
The planner rejects an actor or Creator that differs from the bound view.

Run `commands::http::plan` inside the conditional editor transaction.
Disabled workflows still allow reads and private save or resume requests.
A release review belongs to the release driver. It cannot fall through to a
private review. Only advertise the full capability response when the host
has the actual features, offerings and destinations bound.

| Plan | Host responsibility |
| --- | --- |
| `Ready` | Commit all effects or verify the read guards before sending the result. |
| `Recover` | Commit acceptance, run recovery by the returned IDs and read the resulting draft. Never send the internal accepted operation as a saved draft. |
| `DescribeUpload` | Commit source admission, reauthorize access to the pending file and add a fresh upload descriptor. |
| `Announcement` | Resolve authorized document inputs and commit a private review or an unsent draft. |
| `ReleaseReview` | Use the authorized release driver with its own reviewed evidence. |

Use `Matched::reply` for JSON and HEAD response handling. All replies are
private and uncacheable, including errors before authorization. The Node
adapter adds that cache policy after parsing. This extension also protects
early session, parameter and JSON errors.

Preset captures store reusable settings and an immutable history row.
A selected default supersedes other defaults for the exact same
applicability, incrementing their versions in the same transaction.
A reviewed application binds the selected revision. A retry reuses its
original receipt even after archival. New applications need the current
version. The host must validate settings and templates, supply the actual
metadata profile and recheck permissions before any later delivery.
References to one subject, exact schedules, approved offers, media selections
and private storage details cannot stand in for fresh choices.
The original workflow, receipt and preset-version key formats are retained.

The comparison sends synthetic requests through the original Node adapter,
records its guarded effects and compares the Rust response or continuation.
It also compares setup history, default changes and replay. Live uploads,
release authorization and product routes require their
own qualification.

## Moving private working copies

The private editor handles `GET /studio/content/export` and
`POST /studio/content/restore`. The shared API prefix and HEAD responses
follow the other Studio routes. Supply all saved setup versions in stable
storage order through `Studio::preset_versions`. A host without the complete
inventory reports an unavailable export.

Version one preserves authored content, selected file identifiers, draft
references and setup history. It removes the saved review and operation
history, resets defaults, clears exact release time, commerce offers,
destination accounts, targets, template customizations and follow-ups.
Announcement mode can only be off or draft. Treat the bundle as private.
References, preview selections and embedded content still need current
validation before use. The host validates its own templates and authored
data. Never put credentials or storage capabilities in a draft.

Require a stable restore ID, a bounded body and the exact reviewed archive
on retry. Import accepts up to 1,000 drafts and 1,000 setup versions from
a single source scope. Rebind each draft to the new Creator and actor.
The destination needs active canonical content and current management
permission for Collections. A missing, restricted or mismatched original
leaves a failed object requiring explicit replacement. The planner also
rechecks referenced child Collections and returns their hierarchy to draft
for fresh review. No prior grouping or delivery authorization carries over.

Some earlier archives omit `title`, `arrangementConfirmed` or both. The
archive planner preserves those omissions in the stored draft and the
receipt fingerprint. A missing field grants no confirmation. When present,
the title must be a string and the confirmation flag must be a boolean.

`Plan::Restore` is a continuation. Call `Restore::next` with a fresh
authorized read set and clock. For each `Step::Commit`, conditionally insert
the row, any version history and receipt together. Recheck every input,
including current authority, target versions, stored file checksum,
and the absence of the command and any new record. Repeat after a
successful commit. Resolve ambiguous writes using a fresh consistent read.
Only `Step::Finished` is a successful client response. Bound the work per
request. If interrupted, re-open the same request with the original ID.
Completed items survive a later failure. No cursor needs to survive a restart.

Hosts matching the public Route and Plan enums must handle the added
archive variants before adopting this revision. The original receipt hashes,
per-item keys and portable schema version are unchanged.

## Applying reviewed private edits

Use `POST /studio/content/workflows/{id}/apply-changes` with the operation
ID, expected draft revision, review ID and fingerprint from a save review.
The review must still be current, unexpired and free of blockers. Editing
the working copy invalidates it. Read the target again and require current
editing authority. Collection edits also require management authority on
replay.

`http::Plan::ApplyChanges` carries ordered canonical edits and the matching
draft transaction. Hosts matching `Route` and `Plan` must handle the
additional variants before updating. Commit the entire plan atomically
with conditions on every read, including missing keys, membership,
source custody and the active home. Guard the Creator inventory against
new members or competing hierarchy links. An interrupted client can use
the same request to recover the saved receipt after reauthorization.

* A Work edit can add a verified original, append writing, reorder media,
  change the primary selection and detach unused links. A detach leaves
  the asset, storage and usage evidence intact. References from stored
  and portable body blocks protect an attachment from removal.
* For a staged source, verify its current digest or supply a fresh byte
  inspection of the exact file through `Editor::inspection`. The host must
  verify the physical record at commit. Reuse a derived asset identity
  only when its ownership, storage, checksum and source still match.
* A collection edit can revise child groupings and direct membership.
  Apply organization changes in order. An omitted membership list
  preserves the existing links, and an empty list removes all direct
  links. The resulting graph must be complete and acyclic.

No effect publishes a Work or starts a delivery. Hosts must enforce their
own publication rules before accepting a revision of a live target.

## Existing releases

`GET /studio/content/releases/{id}` returns the preparation and its release
progress. The release projection includes phase and resource references.
It omits private media keys, connected commands and activation ownership.
The host must provide scoped records and client-safe stored error text.

`POST /studio/content/releases/{id}/cancel` can stop remaining work in an
accepted release or one requiring review. It preserves completed outputs.
A host handling `Plan::Control` must follow these steps.

1. On `Control::Cancel`, conditionally commit the cancelled release,
   reopened draft and activity for the requesting actor. Re-read.
2. On `Control::Cleanup`, cancel the stored connected commands under the
   original actor. Repeated callbacks must be safe. Keep the pending
   marker on any unknown outcome. When every callback succeeds,
   call `release::acknowledge_cleanup` against a fresh snapshot and
   conditionally write only the returned release.
3. Re-enter with current access. Return the draft only on `Plan::Ready`.
   A later edit must survive a delayed cleanup acknowledgment.

`POST /studio/content/releases/{id}/resume` checks the original activation
protocol, phase fingerprint, accepted draft and authority of the saved
actor. Supply `Studio::release_actor_allowed` from verified membership.
The requester and the saved actor can be different. Only a host with the
original release runner may commit `Control::Resume`. Run that command
through its existing guarded execution and return newly authorized status.

Keep cancellation and recovery available when new admissions are disabled.
These commands do not approve new releases or revoke past deliveries.
A host without the required bindings must fail before making a change.

## Verification

Run `cargo test --locked --manifest-path rust/packages/content-preparations/Cargo.toml`.
After the repository build, run `node scripts/verify-content-preparations-rust.mjs`.
The latter interrupts real Node saves after acceptance and compares Rust
steps with the observed calls and records. The example binary uses synthetic
permissions and an in-memory test fixture. Durable commit behavior must be
verified separately by each storage adapter.

## Private previews and full manifests

Use `POST /studio/content/workflows/{id}/previews` with
`expectedRevision` and optional `recipes` keyed by Work ID. An authenticated
editor can select prepared files, independent Works or generated previews.
A premium gallery also requires current collection management authority.
A successful request advances the draft revision and clears the old review.
It never publishes content or modifies an existing published gallery.

An independent promotional Work contributes a `body` array to the preview
manifest. An image-only promotion contributes `[]` even when the source
omits the field. Previews made solely from generated or uploaded images
still omit `body`. The distinction affects the canonical ID. Preserve any
previously stored manifests under their original IDs. Rebuilding a preview
may create a separate immutable record and requires a fresh review.

Hosts matching `Route` and `Plan` must support the new `Previews` variant.
Call `Preparation::next` on a fresh scoped snapshot for each step. Verify
the actor, home and every read as commit conditions, including absence.

* Insert a private `Step::Store` representation under its canonical digest
  only if absent. An identical stored output can survive an interruption
  or a later gallery conflict. Never return its file keys to the caller.
* Commit `Step::Apply` as one transaction with the draft, optional
  organization revision, gallery and ordered membership. Reauthorize
  retries and read current state after an uncertain commit.
* Use `representations::full` only with the protection decision from the
  host. Its output is private. Creating a manifest conveys no audience
  or delivery rights.

The `Media` adapter supplies current native placements, verified source
descriptors, immutable private PNG receipts and complete stored manifests.
It must verify scope, custody, bytes and permission to reuse every input.
For image requests, apply the current Creator watermark policy, honor
orientation, enforce the 100 million pixel input bound and reject animated
sources before rendering. Bind the stored file to the source digest,
recipe, watermark and renderer version. Never substitute the original.
If the host cannot verify an input or supply a processor, hold the request.

Text ranges count UTF-16 code units including line separators. Ranges
that split a surrogate pair are rejected so stored text remains valid.
Unknown native bindings and inconsistent stored digests also fail closed.

The preparation comparison suite runs the existing image processor and
checks the Rust plan with the resulting file receipts. It covers real
PNG bytes, manifests, gallery transactions, scope changes and retries.
A host must qualify its renderer and storage adapter separately.

### Private review media

`GET` and `HEAD` on
`/api/studio/content/workflows/{draft}/reviews/{review}/images/{output}/{component}`
use the same verified session and Creator query as other editor reads.
The optional `/api` prefix follows the other preparation routes.

`Plan::ReviewMedia` selects a single stored component under the current
review, draft revision, Creator and home. An unaccepted review still
requires the exact draft fingerprint. Acceptance appends an operation
and changes the draft state, so an accepted review checks its retained
revision, fingerprint and expiry. Malformed or ambiguous evidence fails
closed. Records and file keys stay inside the host.

* Check all current permission and safety targets, including the Work
  and its assets. Read the selected private object under its actual
  custody and version. Enforce the byte limit before and during I/O.
  Resolve connected components and announcement aliases only through
  their own authorized, bounded adapters.
* Recheck the complete read set and session after storage I/O. Pass the
  current time into `Read::finish`. It rejects expiry, a changed manifest
  or staged file digest, unsafe types and unsafe attachment headers.
* Return only the verified bytes with the private response headers.
  Preserve the verified length and omit the body for HEAD. An unreadable
  object returns the generic missing image response. Never fall back to
  a public link, a different version or the original of a preview.

The comparison suite uses the existing HTTP handler, release service
and private representation reader with synthetic in-memory storage.
Additional Rust cases exercise damaged rows, lost scope, expiry during
I/O, response limits and header safety.

## Private announcement authoring

Two POST operations share `Plan::Announcement`. They live under
`/studio/content/workflows/{id}/announcement-draft` and the same path
with `/review` appended. Both forms also accept the API prefix. The only
client precondition is the expected workflow revision. The server chooses
the actor, review ID, clock, template data, source links and media.

* Resolve the subject, all current targets, Creator, available destinations
  and public links inside the same guarded read. Use the actual template
  renderer, normalization rules and destination-specific documents through
  `announcement::Documents`. A text-only authoring template can omit a
  public URL. The default template and linked reviews require a durable URL.
* For reviews, provide the rules revision and only media staged under current
  authority. Keep immutable file receipts and source fingerprints in the
  private release. Return just the response projection. Recheck the entire
  read set and atomically save the reviewed draft and its matching release.
  A failed review never creates a publication.
* For direct drafts, reject selected media, load the existing publication
  by the server-derived ID and verify the original idempotency binding.
  Claim the ID and key with the unsent authoring row and its projection in
  one transaction. On replay return the stored row after current access
  checks. Neither operation approves a release or contacts a provider.

Hosts matching `Route` or `Plan` must implement both authoring paths.
The local comparison covers field-level document inputs, release records,
rendered previews, unsent claims, access changes and retry behavior.
Host storage, policy and media verification require separate evidence.

## Native release review

`POST /studio/content/workflows/{id}/review` (also with the `/api` prefix)
retains its existing `Plan::ReleaseReview` result for publication requests.
Pass the authorized request to `commands::release::review::prepare` with
a fresh server ID, clock, Creator, policy revision and host evidence. Use
`review_save` only for a private save. The publication planner supports
native full and preview representations with announcements disabled
or a single unsent announcement draft. The additional host contracts
below cover premium offers and targeted announcements. Connected
publication and release execution remain separate.
Reject the whole request if any required part cannot be prepared.

* Read complete native publication history and the current membership of
  included groupings in canonical order. Verify holds, original file
  custody, preview permissions, saved representations and rules in the
  same scope. Resolve the saved local clock time in its named zone using
  the selected occurrence and UTC offset. An instant on its own cannot
  establish that this is the reviewed release time.
* On `Review::Draft`, use the supplied request and exact prepared outputs
  to stage private media. Resolve links under the original authority and
  call `Draft::finish` with the guarded announcement context and documents.
  A failed continuation has no release to commit. Keep any materialized
  bytes and their usage records covered by the host's recovery protocol.
* For a ready result, compare the complete read set, insert the new
  release if absent and update the draft together in one transaction.
  This coalesces the intermediate preview and review updates, preventing
  a partial review from surviving a rejected request. Save the audited
  outcome and return only `Prepared::response`. File custody, full
  representations, prior exposure and publication fingerprints belong
  in the private record. The five-minute review cannot authorize delivery.

Run `node scripts/verify-content-preparations-rust.mjs` after building
the packages. The local fixtures compare complete private records and
HTTP projections against the original coordinator, normalizing the
server-generated release timestamp to the same fixed clock. Additional
failure cases exercise stale authority, conflicting IDs and unavailable
evidence. No provider or queue is active during these checks.

### Protected collection reviews

A host enables premium review by implementing `Evidence::collection_offer`.
The default implementation keeps it unavailable. Resolve the saved offer ID
inside the authorized Creator, tenant, deployment and cell. An absent offer
and an unavailable store are different outcomes. A client cannot supply
the offer record, eligibility result or version fingerprint.

For a Commerce ID return the authorized published version, its Creator and
premium visibility, and the current connection identifier and merchant in
the same snapshot used by the release service. Check connection eligibility
and deployment before returning it. Guard the version, eligibility,
connection and gallery relationship through every media write and final
commit. Existing published premium groupings use their scoped grouping ID.

The reviewer checks that the linked preview gallery still belongs to the
protected collection. The offer must cover each full collection. Proposed
terms must match the version's currency, exact minor units, billing,
support address, licence and download benefits. A follow-up or a full
native destination still uses the approved preview. Full representations
and the offer fingerprint stay in the private release. No purchase, grant,
publication or charge occurs. Acceptance and execution must recheck the
current offer and fingerprint before any effect.

### Native review with selected announcement destinations

`release::review::prepare_with_targets` extends private review without
changing the original `prepare` or `Review` contract. A host that has
no destination authoring adapter can keep calling `prepare`. It will
continue to hold a targeted review. The extended entry also accepts
the original untargeted flows through `ReviewWithTargets::Untargeted`.

For a `Targeted` continuation, retain the same authorized snapshot.
The trigger preserves destination IDs in the author's order. Preview
documents use the order of the current destination catalog within each
step. A selected draft remains a draft. An automatic trigger after
publication only records intent. Neither mode approves or sends a message.

1. Read the subject, included Works, outputs, collection references and
   steps from the continuation. Stage only the requested private media,
   with the rendered alt text and caption for each step. Keep the immutable
   receipt and storage accounting even after a later review conflict.
2. Call `finish` with the same trusted context, configured public origin,
   document adapter, guarded collection baseline lookup and staged inputs.
   Every collection needs current evidence. Bind even a baseline miss to
   the final transaction. The supplied value must come from the host's
   baseline resolver. A client cannot supply a binding, baseline, media
   alias, Work selection or destination document.
   For a Work release without a collection, a cover must come from an
   approved image output. Supply its Work ID in `sourceWorkId` on the
   single staged image. Verify the exact approved file and check the
   selected Work's current rights before staging. The same requirement
   applies to an unsent draft. Collection covers retain their existing
   checks and fingerprints.
   When a preview still needs storage, supply the complete staged blocks
   and only the receipts already verified. Missing receipts still require
   document validation. `Ok(None)` has no committable record. The host
   can store its pending object under guarded authority and start a fresh
   review. A missing receipt alone never authorizes a new write.
3. Guard the current authority, Work and collection versions, source files,
   catalog, rules, stage receipts, destination permissions and all read
   misses. Commit only a complete, bounded result as for untargeted
   review. Repeated private file references in the release identify uses
   of one staged object. Claim its alias and charge storage only once.
   Expose only `Prepared::response`. Delivery needs separate authorization.

The local comparison covers selection order, overrides, scheduled
follow-ups, shared and distinct media, source identity, scoped baselines,
private projections and stale or ambiguous bindings. The template and
release coordinator run locally. There are no provider writes.

### Shared review images

Each rendered destination can reference the same staged image. A release
may retain one entry per destination document, including a follow-up.
A GET or HEAD must resolve the requested document and block uniquely.
Repeated staged file entries must be identical and match the number of
documents using the image. Each such document must have one corresponding
destination in its step. The host still verifies one immutable receipt
under the current authority and the response never exposes it.

The single-entry and unstaged image formats remain supported. Ambiguous
selectors, extra copies and changed custody fail closed before storage I/O.
No stored format, URL or response contract changes.

### Accept a reviewed release

`POST /studio/content/workflows/{id}/release` and its API-prefixed form now
select `Route::AcceptRelease`. Handle the new `Plan::AcceptRelease` explicitly
in every host. The caller supplies `expectedRevision`, `operationId`,
`reviewId` and `fingerprint`. All authority, target and media evidence comes
from the scoped host. Keep the operation disabled until the host can drive
and recover the stored command.

Call `release::review::accept::plan` on a fresh, guarded snapshot. Resolve
the dedicated release receipt (including its absence) and enlist custody
and physical integrity checks for the exact staged media. Admission checks
review freshness, signed-in and saved actors, group membership, publication
versions, current eligibility, offers, source media and destination bindings.
A stale or blocked review cannot be accepted. An elapsed release time, a
hold, changed activation protocol, incomplete output pair or mixed connected
command also stops admission.

* For `Admission::Commit`, atomically store the operation receipt, accepted
  private release and reserved draft under all read conditions. Enlist any
  host audit and durable wake-up in that transaction. Re-plan on contention.
* For `Admission::Replay`, reuse the original release ID. A lost reply needs
  the same operation ID and request. A changed digest conflicts. Never
  create another release or repeat a publication to reconstruct the result.

Both paths require the host to reauthorize and drive or reconcile that
release, then read fresh public status. Keep the private command, evidence,
and receipt out of HTTP responses. An unsent announcement remains unsent.
The local comparison uses the reference coordinator through the commit and
checks its run handoff. The test installs no publisher or external transport.

### Advancing accepted Work publications

Use `release::review::accept::work::plan` for free native Work releases with
announcements off, one step per authorized snapshot. `supports` is a routing
hint. Resolve the saved actor independently of any caller and recheck the
original receipt, scope, publication records, source permissions and current
rules. The draft fingerprint excludes the review, the reservation state
and the final operation ID added by acceptance. The review's five-minute
expiry applies before admission. A scheduled command runs at its saved
instant, with a maximum lateness of one day.

* `Idle` requires no writes. A cancelled or completed command cannot restart.
* `Publish` identifies the current Work, the reviewed public and optional
  private representations and any existing publication. Use the host's
  native adapter. Commit the publication, intent, discovery and placement
  changes together with the supplied release. Never expose the private
  companion. An unknown transaction result requires a fresh read.
* `Finish` commits the completed release and draft together. Prior output
  IDs must form an ordered prefix. Each output must still have one matching
  live publication with the reviewed visibility and manifest.
* `NeedsReview` preserves the recorded successes and stops further work.
  Commit it with the same read conditions. An error has no write authority.

The host must verify the exact current evidence in `Execution::output_allowed`
and guard it through the transaction. Supply any current moderation and
approval checks there. A missing read fails closed. Keep groupings, paid
access, connected destinations and announcement plans with their own
coordinators. The local comparison exercises the original coordinator using
only local publication ports. It covers immediate and scheduled execution,
repeats between outputs, changed policy, prior edits and completion.

### Native collection and Volume execution

Use `commands::release::review::accept::collection::plan` for an accepted
native release with at least one gallery and announcements disabled.
The host must provide the same actor, Creator, tenant and cell on every
turn. Recheck management authority, current Work rights, the reviewed
offer for protected content and every publication decision. The collection
destination comes from the host. A request cannot select it.

A `Work` result follows the transaction rules above. A collection
`Publish` advances exactly one gallery. Guard the entire read set and
atomically store its collection, organization, optional replacement
preview placements, draft, release and private checkpoint. Preserve
existing members when the preview is absent. Keep full premium outputs
private. A preview placement needs the exact reviewed live representation.

Use the release identity in the scoped host journal to read and guard
`collection_checkpoint`. Store the opaque digest returned by the planner.
It binds the expected collection revisions, ordered membership, affected
publications, draft and release after our own transaction. Keep this
evidence separate from the public representations. A new release has no
checkpoint. Never synthesize one from current data for a partially saved
legacy command. Hold a missing or conflicting checkpoint for review.

After an uncertain result reload all rows. The accepted draft may now
contain higher collection revisions. The planner checks the ordered
completion prefix and reconstructs the original review before accepting
those revisions. The comparison suite captures each commit of the reference
coordinator and tests continuation from those snapshots. It also exercises
lost replies, disallowed members, changed offers and competing edits.

## Editing Work discovery participation

`commands::participation::Edit::plan` returns a complete replacement for
the retained Work participation value. The caller supplies a verified
actor, tenant, Creator, home cell, Work ID and timestamp. A required policy
callback checks permission for the requested state and the host's current
availability and consent rules. Read the Work and all authority evidence
in the same conditional snapshot. Commit the replacement with its audit
evidence and guard the prior record, including absence. Recheck on a stale
snapshot. This command never edits a publication, visibility or a feed.

The retained PUT accepts `eligible`, `opted_in`, `removed` and `none`.
An unknown or absent state withdraws participation. Only a removal carries
a reason, trimmed and bounded to 1,000 UTF-16 units. At the boundary a
supplementary character is kept only if both units fit. The resulting
record never contains an isolated surrogate. Validate transport, body
limits and JSON before calling the planner. A malformed request must never
be treated as an empty object.

## Capability responses

An asynchronous host can construct `commands::http::IntakeCapabilities`
from the active storage contract and the caller's collection role. Use
`response(None)` for intake alone. For the full response, supply
`Some(Capabilities)` with the current Creator's authorized choices
and a local management URL. The host must filter private fields, preserve
the intended order, and recheck authority before sending the response.
If a required list cannot be read, fail the request. A partial response
could hide a previously selected destination. Availability in this list
does not authorize a write.

The synchronous HTTP planner uses the same projection. No route, request,
persisted field or response shape changes.
