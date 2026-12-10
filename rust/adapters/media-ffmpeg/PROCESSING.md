# Source-bound audio and video processing

`processing` adds reusable Rust counterparts to the existing Node audio, video
and poster processors. Existing probe/frame helper signatures remain unchanged.
The crate is still unpublished; downstream applications select a reviewed source
revision explicitly. There are no product policies, credentials, job queues or
application deployments in this adapter.

- `AudioProcessor<T>` admits a versioned audio source against an injected profile,
  creates an MP3, and verifies its signature, stream set, stereo 44.1-kHz encoding,
  duration and byte budget before returning it.
- `VideoProcessor<T>` admits one video and at most one supported audio stream,
  creates an MP4, and verifies H.264, even bounded dimensions, rotation, duration,
  stream count and optional stereo 48-kHz AAC audio.
- `PosterProcessor<T>` verifies source video metadata, extracts the initial frame
  and checks JPEG signature and byte budget.
- `validate_audio`, `validate_video` and `frame_plan` are metadata admission
  mechanisms. They do not prove that every input byte can be decoded.
- `NativeTools` implements the injected `MediaTools` port with explicit local
  FFmpeg/FFprobe paths, command timeouts, concurrent bounded stdout/stderr reads,
  metadata removal and no shell or downloads. It uses the same encoding arguments
  as the Node adapter. Existing output paths cannot be overwritten by video
  encoding. The caller supplies and qualifies its executable versions/sandbox.

`MediaInput` owns its bytes, MIME type and source version. Processor construction
owns profile JSON and copies limits; asynchronous work cannot mutate the admitted
input through the original caller. Version identifiers are preserved verbatim in
`audio:`, `video:` and `poster:` rendition IDs and `sourceVersionId` fields. Input
bytes are staged with mode 0600 in a private attempt directory, which is removed
on success, failure or future cancellation. Child tools are killed on cancellation;
explicit timeout/failure paths also await their termination. Returned results
contain owned bytes and metadata only, never partially completed outputs.

`ProcessedMedia::to_json()` exposes the existing MediaProcessor result shape for
bridges/tests: metadata, source-bound renditions (including byte length and byte
array), and `measuredUnits: 1`. Metadata profiles are JSON values to preserve the
existing FFprobe/JavaScript boundary. Failure messages are adapter diagnostics,
not stable HTTP error codes. Products still own authorization, accepting writes,
leased jobs, storage accounting, publication and durable failure evidence.

## Qualification

With Node 22.5+, built processing/FFmpeg workspaces and the reviewed Rust toolchain:

```sh
cargo +1.100.0 test --locked --all-features --manifest-path rust/adapters/media-ffmpeg/Cargo.toml
node scripts/verify-media-processor-rust-parity.mjs
TEST_FFMPEG_PATH=/absolute/path/ffmpeg TEST_FFPROBE_PATH=/absolute/path/ffprobe \
  node scripts/verify-media-native-rust-parity.mjs
```

The scripted suite compares actual Node and Rust metadata admission, full output
bytes, rendition lineage, tool calls, reserved byte limits and private-file cleanup.
The native suite generates synthetic WAV/MP3/MP4/WebM fixtures locally, compares
complete bytes/metadata from both actual processors, and independently decodes
every successful output. It requires explicit tool paths and never silently skips
qualification. It also checks malformed media and undersized output reservations.
No committed source media, live services, credentials or financial effects are used.

The shared-adapter CI runs both suites independently. This component evidence does
not qualify a complete managed host, image processor, sequence renderer, API route,
worker journal, public delivery path or downstream application. Downstream
composition and compatibility-pin changes require companion review before any
backend capability can be marked ready or its retained Node implementation removed.

## Reviewed executable startup

`reviewed_tools::verify` accepts injected FFmpeg/FFprobe paths and SHA-256 digests,
codec requirements, command timeout and poster width. Both files must be regular,
non-symlink executables between one byte and 256 MiB. Both digests are verified
before either program executes. The file's device, inode, size and modification
time must remain unchanged across hashing. A growing input is bounded too.

Startup then runs `ffprobe -version` and `ffmpeg -hide_banner -encoders` serially,
with a five-second timeout and a two-MiB limit for each stdout/stderr stream.
Audio requires the `libmp3lame` token; video requires `libx264` and `aac`. Required
codecs are caller policy. A successful `VerifiedTools` owns the actual `NativeTools`
for subsequent processing. It cannot be constructed from a readiness flag or a
serialized report and makes no claim about authenticated principals, persistence,
whole media-registry parity or application readiness. Existing direct native-tool
APIs remain available to independently qualified callers.
