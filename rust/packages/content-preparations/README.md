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

## Verification

Run `cargo test --locked --manifest-path rust/packages/content-preparations/Cargo.toml`.
After the repository build, run `node scripts/verify-content-preparations-rust.mjs`.
The latter interrupts real Node saves after acceptance and compares Rust
steps with the observed calls and records. The example binary uses synthetic
permissions and an in-memory test fixture. Durable commit behavior must be
verified separately by each storage adapter.
