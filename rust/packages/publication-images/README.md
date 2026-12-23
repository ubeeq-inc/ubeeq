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

## Local verification

Run from the repository root with Node.js 22.5 or newer and Rust 1.100.0.

```sh
npm ci
npm run build --workspace @ubeeq/core
cargo fetch --locked --manifest-path rust/packages/publication-images/Cargo.toml
cargo test --locked --offline --manifest-path rust/packages/publication-images/Cargo.toml
node scripts/verify-publication-images-rust-parity.mjs
```

The comparison script supplies synthetic fixtures to the driver on standard input.
It is used by the comparison script and is outside the library API.
