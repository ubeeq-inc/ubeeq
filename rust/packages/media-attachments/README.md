# Media attachments

`ubeeq-media-attachments` is a pure Rust library for applications that
accept local attachments or permanent video links. It has no storage,
transport or credential access.

- Bound the input stream before buffering. Call `File::inspect` with
  the bytes, expected MIME type when known, and the host's byte limit.
  It checks PDF header and end markers, MP4 file type boxes or a WebM
  signature. The signatures alone cannot prove that a file is safe or
  playable. Apply scanning and validation appropriate to its intended
  use. Keep the original separate from any public copy.
- Use `File::filename` to produce a display label with an appropriate
  suffix. Generate storage keys independently. Authorize the target
  Creator and Work and check revisions before committing an attachment.
- `Video::parse` accepts a bounded YouTube, Vimeo or Bunny link and
  constructs both URLs from provider identifiers. Bunny links with
  token or expiry parameters are rejected, including mixed case. A valid
  Vimeo viewing hash remains in both URLs. Treat these URLs as sensitive.
  Do not include them in logs or expose them to unauthorized viewers.
  This function performs no remote lookup or visibility check.

Run `cargo test --locked --manifest-path rust/packages/media-attachments/Cargo.toml`.
