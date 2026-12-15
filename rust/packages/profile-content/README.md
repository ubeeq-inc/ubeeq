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
