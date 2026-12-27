# Publication reconciliation

Compare previously authorized content snapshots using the JSON contract
of `@ubeeq/integrations`. The Rust crate has no transport or storage
dependencies. Retain only meaningful content in the input. Omit private
transport details, provider identity and access credentials.

* `stable_json` sorts nested array items by their normalized JSON and
  enumerates numeric object indices first. It preserves duplicates and
  uses English collation for the remaining keys. Use this only for
  unordered reconciliation fields. Encode meaningful sequence positions
  explicitly. A missing field differs from a present null. The depth
  bound is 128 levels. Numeric values follow JavaScript Number semantics.
* `diff` returns changed fields in UTF-16 key order and keeps the original
  field values. `observe` starts with the first remote snapshot, keeps a
  divergent baseline and owns all nested evidence. Supplying a changed
  baseline is a caller decision.
* `resolve` requires confirmation for every choice. A detached copy only
  drops the requested top-level keys. All results are proposals. Before a
  write, bind the decision to current versions, account, cell, tenant,
  Creator and caller permissions, then commit conditionally.

Run locked Cargo tests and `node scripts/verify-publication-reconciliation-rust.mjs`
after building the integration package. The driver compares all five
statuses and checks first observations, edited and removed fields,
nested values, detached copies and denied resolutions.

## Discord publication sources

Use `discord::Catalogue` for a single authorized tenant, Creator and cell.
Resolve the current Work and attached assets from a consistent read. Supply
an entry for each requested Work, even after deletion. Preserve the original
store's distinction between an omitted Work and an explicit JSON null.
A failed lookup must fail the read. Only pass `None` for a collection after
confirming that the post is independent or the collection is absent.

`images_changed` compares sent image files with the current assets. Text
edits, non-image files and separate collection covers do not affect this
decision. `source_signature` passes the editor's canonical bytes to the
host fingerprint function. It uses the same unordered reconciliation
rules as `stable_json`, including repeated references. Do not log or
persist these bytes. Bind any approval to the current scope and revision
and check authority again before a provider operation.
