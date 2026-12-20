# Profile content

This unpublished Rust crate implements the display rules from the core
`profile-content` and `content-slugs` modules. Hosts choose the label
domains, custom-link policy, slug fallback and limits. No network, identity
or persistence adapter is involved.

- `SlugPolicy::new` validates the fallback and optional limit. Use
  `normalize` for URL labels. The history helpers retain first-seen order
  and match normalized aliases. The host must still reserve names and
  aliases atomically in the correct instance.
- `normalize_profile_external_links` consumes the first 12 inputs by default.
  Recognized labels require the configured host or a subdomain. Links
  are for display only. Do not use them as authorization for HTTP requests.
- `sanitize_limited_rich_text` produces a small set of formatting tags.
  `limited_rich_text_to_plain_text` decodes entities for plain text sinks.
  Never insert its plain text result as HTML.

Text limits count UTF-16 units. A split surrogate pair becomes U+FFFD
because Rust strings must be well-formed Unicode. The comparison script
applies `toWellFormed()` to the corresponding JavaScript output and
reports how often it needed this conversion. Other strings are compared
directly. The string helpers take a string after the caller checks the input
type. An absent optional field remains the caller's responsibility.

## Verification

After `npm ci` and `npm run build --workspace @ubeeq/core`, run these commands
from the repository root.

```sh
cargo test --locked --manifest-path rust/packages/profile-content/Cargo.toml
node scripts/verify-profile-content-rust-parity.mjs
```

The second command runs the built core and a local Rust example against
the same deterministic cases. Its Cargo invocation uses the offline cache.

## Stored post content

The `posts` module shares the editor's original stored form with Rust hosts.
Use `parse_stored_post_blocks(&input)` for the block tree. It accepts the
portable and stored keys, retains opaque object payloads and preserves
positions when generating IDs. Unsupported blocks are skipped. A preflight
counts ignored fields and metadata against 10,000 values and 64 levels of
containers. The Rust path also rejects a total of more than 10 MiB of
generated IDs to bound repeated copies of supplied parent IDs. These
limits return `invalid_content_structure`.

Use `parse_authored_post_blocks(&input)` for editors that call the core
parser with `{ unbounded: true }`. It preserves the full `text`, `quote`
and `html` strings in each nested block. The normal display limits for
captions, authors, URLs, MIME types, titles and labels still apply, as do
all structural budgets. Bound the request size before decoding. Both
parsers retain raw HTML and require safe rendering by the host.

`parse_stored_post_media_references(&input, default_discoverable)` retains
comparison items, credits, order and explicit discovery choices. Hosts
choose the default. `text_prefix` counts UTF-16 units and replaces a split
surrogate with U+FFFD, as in the profile parser. Use it for display text.
Never authorize storage, publication or URL access from normalized input
alone. Hosts still need to check referenced assets, entitlement and
renderer safety.

Run `node scripts/verify-post-content-rust.mjs` from the repository root
after building core and fetching the locked profile crate dependencies.
The script compares TypeScript with the Rust example, including the text
boundaries. The generated ID limit has a separate Rust test.
