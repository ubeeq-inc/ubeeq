# Historical announcement snapshots

`validate_snapshot(&serde_json::Value)` checks normalized content using the
same contract as `validateHistoricalSnapshot` in `@ubeeq/core`. It accepts a
snapshot with blocks, attachments, layout, links and tags, plus optional
retained source data. It returns a fixed error and never includes rejected
input in the diagnostic.

* The serialized snapshot limit is 2 MiB, including escape sequences.
  Text limits count UTF-16 units. Formatting offsets count Unicode code points.
* Attachment IDs and positions are unique within a snapshot. Layout and
  content references must resolve. An archived attachment requires an
  asset ID. Its presence does not prove ownership or availability.
* Public links must already be normalized. A link that would lose private
  query parameters or a sensitive fragment during normalization is rejected.
  Attachment addresses require HTTPS without credentials, query or fragment.
* Retained source JSON must already have the serialization and field limits
  produced by the core sanitizer. Preserve the original serialized string
  and object order. The validator never rewrites or fetches it.

The host supplies authenticated context, checks ownership of archived
bytes and controls persistence. A valid snapshot does not authorize any
download, remote request, publication, edit or deletion. Keep unsanitized
transport objects out of logs and storage.

## Local checks

Build `@ubeeq/core`, fetch the locked dependencies and run the locked
crate tests. From the repository root, `node scripts/verify-historical-announcements-rust.mjs`
compares generated, synthetic cases against the TypeScript implementation.
The example reads one JSON value per line and emits only validation outcomes.
