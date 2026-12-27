# Reviewed batches

Use `ubeeq-reviewed-batches` when a user confirms a selection that is
too large for a single conditional write. The package has no runtime
dependencies and does not read storage, grant permission, or execute
an action.

## Host contract

1. Derive the tenant, cell, Creator and actor from trusted context.
   Authorize the operation. Build an ordered list of eligible snapshots
   once. Include the stable ID, revision, update time and archive time.
   Choose a fixed layout for the lifetime of the review.
2. Use `Layout::prepare` to validate the selection, including excluded
   rows in the limit. Store the eligible rows in order, split at the
   configured chunk size. Bind each chunk to its review and index. Use
   immutable, conditional storage, or authenticate the contents. The
   library checks binding and shape. It cannot detect replacement of
   one well-formed row by another in untrusted storage.
3. Expose the review ID only after the chunks and header are durable.
   Require explicit confirmation. Reload the stored header in the
   authenticated scope. Recover the command from that header. Use
   `Layout::window` with server time in milliseconds and a zero-based
   eligible offset. The window identifies one chunk and the next offset,
   if any. `Window::targets` rejects a mismatched header or index,
   malformed rows and missing or extra entries.
4. Recheck current authorization, expiry, eligibility and
   `Snapshot::matches` before each conditional write. Include the same
   preconditions in the transaction. Commit a scoped result with the
   change. Return a previously committed result on retry after verifying
   authority. Never replay an uncertain external write.

Version and validate the host's persisted representation independently.
Treat identifiers as opaque and use unambiguous storage keys. Validate
the actual timestamp syntax in that representation. The library compares
the recorded timestamps exactly, including the absence of an archive
time.

Run `cargo test --locked --offline --manifest-path rust/packages/reviewed-batches/Cargo.toml`.
