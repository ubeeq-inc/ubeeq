# Public Bunny links

This unpublished crate formats unsigned links and validates identifiers locally.
Callers must check the current actor, Creator, connection, resource rights and
visibility. Use a separate authorized playback flow when signing is required.
No method reads credentials or calls the network.

- `stream_url(library, video, Player::Play)` returns the public player URL.
  `Player::Embed` turns off autoplay and preload.
- `storage_path(path, directory)` encodes UTF-8 path segments and preserves
  the directory marker. A root directory uses the empty string. Supply a
  raw path without a leading slash, percent escapes, dots as path segments,
  query, fragment, backslash or control characters. The original input limit
  is 1,024 UTF-16 code units.
- `cdn_url(hostname, path)` takes a pull zone hostname under `b-cdn.net`.
  Errors identify the invalid field without echoing the input.

## Local checks

From the repository root, run `npm ci` and `npm run build` to build the
JavaScript fixtures. Then run the following commands.

```sh
cargo test --locked --manifest-path rust/integrations/bunny/Cargo.toml
node scripts/verify-bunny-links-rust-parity.mjs
```

The comparison uses the original integration helpers for 112 examples
including 80 invalid inputs. It exercises URL construction only. It never
fetches a link or verifies whether a video is available.
