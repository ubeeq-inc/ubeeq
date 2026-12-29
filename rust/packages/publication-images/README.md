# Publication images

This library implements the selection, delivery evidence and comparison rules
from [the core contract](../../../packages/core/src/publication-image.ts) in
Rust. It has no network, storage, renderer or JavaScript runtime dependency.

## Host responsibilities

- Authorize the actor and load the current Work, Publication, connection,
  Creator, membership list and available renditions in the same cell.
  Use the JSON fields from `ResolvePublicationImageInput`. The request may
  constrain the expected collection. It cannot supply membership or authority.
- Pass a watermark validator to `validate_selection` and `resolve`. Return only
  normalized public settings. This function must be deterministic and accept
  its own output. For a host that does not support watermarks, reject supplied
  settings with `Error::InvalidSelection`.
- Inspect `blockers` even when `resolve` succeeds. A blocked selection can be
  displayed to its owner for correction. It must never be sent or substituted.
- Use `validate_review` to check the shape of a server-created
  [approval](../../../packages/core/src/publication-delivery.ts), including
  target uniqueness and any remote transition. Keep the snapshot and file
  reference private. Validate the file bytes and current authority separately.
- Before storing a confirmed delivery, verify the operation, project only the
  public evidence fields and call `validate_delivery`. Keep private references
  in the operation store. Timestamps without an explicit offset use UTC.
- Use `compare` with the saved evidence and the current resolved image. The
  result identifies the reviewed difference. The caller enforces authority,
  revisions and durable dispatch independently. An accepted difference cannot
  clear a blocker or confirm an unknown delivery.

The legacy configuration revision is zero only when absent. Explicit null
is invalid. `canonical_json` and `fingerprint` reproduce the public JSON
representation, including UTF-16 key ordering, integer property names and
ECMAScript number formatting. Use finite JSON values with valid Unicode.
The public [selection and delivery guide](../../../docs/publication-images.md)
describes inheritance and the two fingerprints.

## Transactional commands

The `commands` module plans settings changes, adoption of a verified
operational publication, adaptation of an unused copy and explicit target
moves. It preserves the command service's request, target, identity, remote,
copy and audit keys. A changed selection advances its own configuration
revision. A no-op still creates a receipt. Repeating a request returns the
original applied revision without undoing later edits.

1. Load the Work and Publication in a transaction using authenticated scope
   and the current home cell. Construct a `Subject` from those records.
2. Implement `Transaction` with current authority, admission, account,
   watermark, inventory and selection policies. Resolve the target, intent
   and existing remote binding from trusted records. Do not accept them
   from a settings request. Check current authority again for a replay.
3. For an adoption followed by configuration, pass the prepared publication
   and pending claims into the second command inside the same transaction.
   Discard the whole transaction on any failure. Preserve every claim and
   audit from both plans. Never delete a prior target claim during a move.
4. Guard every input through commit, including role and policy state,
   operation state, absence of conflicting claims and the original Work
   and Publication revisions. Stamp record metadata, insert claims and
   audits conditionally and save the final publication and host intent
   atomically. Return success only after commit. On uncertain commit,
   re-read the receipt under current authority before retrying.

The planner fails closed for mismatched routing, ownership or binding
evidence. Hosts retain responsibility for fencing concurrent changes and
for storage.

## Reviewing and approving image delivery

Implement `DeliveryTransaction` alongside `Transaction` to use
`Subject::review_image` and `Subject::approve_image`. The existing settings
and preparation commands still produce no delivery records.

1. Check `DeliveryAction::Review` and `DeliveryAction::Approve` independently.
   Load the current account, connection, asset and immutable rendition,
   ordered targets, rights and access policy in the authenticated home cell.
   Return the server snapshot from `review_snapshot`. Never accept the
   snapshot from the requesting client. Persist a short-lived review bound
   to the verified actor. Keep private file references out of responses.
2. For a new approval, verify that the actor owns the unexpired review and
   chose the exact operation kind and fingerprint. Supply a stable request
   ID. The planner recomputes the review and checks the remote binding and
   any prior active delivery before it creates a plan.
3. Apply `DeliveryPlan::change` with the operation and pending outbox row in
   one conditional transaction. Guard the review, all source revisions,
   authority, earlier operation and absent keys. Record any host scheduling
   data in that transaction. A new operation starts in `PREPARED` with a
   zero fence. Only a committed outbox may wake the delivery worker.
4. Recheck authority before replay. Resolve an existing receipt before
   rendering another image or creating a new job. A replay returns the
   saved operation with no writes. Changed inputs conflict. Missing or
   inconsistent evidence requires reconciliation. An uncertain delivery
   must never be retried solely because approval succeeded again.

No provider request is made by these commands. The worker remains
responsible for final authority, dispatch fencing and remote verification.

## Local verification

Run from the repository root with Node.js 22.5 or newer and Rust 1.100.0.

```sh
npm ci
npm run build --workspace @ubeeq/core
npm run build --workspace @ubeeq/persistence
cargo fetch --locked --manifest-path rust/packages/publication-images/Cargo.toml
cargo test --locked --offline --manifest-path rust/packages/publication-images/Cargo.toml
node scripts/verify-publication-images-rust-parity.mjs
node scripts/verify-publication-image-commands.mjs
```

The scripts use synthetic inputs and test-only drivers. Command comparisons
use the public persistence service and check every planned record and error.
