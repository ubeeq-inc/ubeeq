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
contract tests exercise preferences and proposed changes separately. No
test needs a provider account or a live page.
