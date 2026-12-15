# Announcement templates

This Rust library implements the core announcement renderer for self-hosted
workers. It has no Node runtime dependency, network access or storage layer.
Hosts authorize the creator, scope the evidence to the tenant and cell, and
supply current link and count evidence. A URL passing syntax and credential
checks still requires the host's publication and access checks.

`render` takes the JSON object accepted by `renderAnnouncementTemplate`
and returns content blocks. Supply a template, values, and optionally
platform, destinationKey, links and sharedCountsAvailable. Publication link
keys are JSON arrays serialized as strings containing the literal
`publication`, the collection ID (empty for the current collection) and
the destination key. Preserve object insertion order when decoding patches.

Use `blocks` to select the effective message for one destination before
checking its dependencies. `template_links` enumerates links in all variants
for editor use, including inactive overrides. Requiring every link returned
by that function could block an unrelated destination.

`render_text` expands a caption or alternative text. `presentation` returns
merged shared, platform and destination settings for a valid template.
`durable_url` checks a candidate link without rewriting it.
`Error::code` distinguishes malformed input, missing durable links and
counts that require per-destination review. Generic block validation
failures map to `INVALID_INPUT`. No partial document is returned on error.

From the repository root with Node 22 and Rust 1.100.0 installed, run

```sh
npm ci
npm run build --workspace @ubeeq/core
cargo test --locked --manifest-path rust/packages/announcement-templates/Cargo.toml
node scripts/verify-announcement-template-rust-parity.mjs
```

The comparison invokes the built core package and a local Rust example.
The example is a test driver only. Consumers should call the library
directly from a worker and retain their existing authorization, evidence,
idempotency and publication controls.
