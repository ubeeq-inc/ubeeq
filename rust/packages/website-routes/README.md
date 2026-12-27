# Website routing contracts

Use this Rust library to check a proposed website revision before editing
or rendering. Its nine helpers implement the corresponding website helpers
from `@ubeeq/core`. All inputs are local snapshots. No helper fetches a URL,
saves records, renders private media, or grants permission to publish.

* `website_routes` returns an ordered map of page IDs to directory routes.
  It validates theme and navigation, named galleries, gallery selections,
  embedding and redirects together. Pass the complete candidate site.
* `website_historical_redirects` carries page and named gallery links forward
  using stable resource IDs. Supply the saved revision and only confirmed
  releases of the same site, newest first. A previous editable revision from
  another workspace or site is rejected. Unrelated releases are ignored.
  Apply the returned redirects to the candidate and run `website_routes`
  to validate the final revision before saving.
* `website_path` and `website_named_gallery_path` normalize unencoded path
  segments once. Supply the original slugs, without query or fragment text.
* `website_external_url` validates a display link. Contact mode also permits
  mail links. Keep outbound network authorization separate.
* `website_embedding_origins`, `website_frame_ancestors` and
  `website_embed_code` validate origins, select the frame policy and produce
  the escaped frame and optional full-site link.
* `resolve_website_gallery` accepts a scoped publication selection and the
  already authorized mappings. The workspace, publication, destination,
  account and optional Space must agree. Omission and fallback require an
  explicit policy. Local rendering requires approved public assets.

The host must authenticate the actor and recheck the website workspace,
Creator, asset rights, active holds and saved revision at commit. Consume
only typed domain records from trusted storage. Machine codes and messages
are part of the contract. Invalid URLs never appear in diagnostics.

## Local comparison

Build the core package first with `npm run build --workspace @ubeeq/core`.
After fetching the locked Cargo dependencies, run these commands from the
repository root.

```sh
cargo test --locked --offline --manifest-path rust/packages/website-routes/Cargo.toml
node scripts/verify-website-routes-rust.mjs
```

The fixtures check the core helpers and Rust on the same synthetic data,
including every theme, intent and page template. Update both the palette
and comparison cases when changing the core design catalogue.
