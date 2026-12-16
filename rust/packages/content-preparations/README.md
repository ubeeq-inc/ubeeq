# Private draft recovery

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

## Verification

Run `cargo test --locked --manifest-path rust/packages/content-preparations/Cargo.toml`.
After the repository build, run `node scripts/verify-content-preparations-rust.mjs`.
The latter interrupts real Node saves after acceptance and compares Rust
steps with the observed calls and records. The example binary uses synthetic
permissions and an in-memory test fixture. Durable commit behavior must be
verified separately by each storage adapter.
