# Owned sequence rendering

`sequence::Renderer<T>` composes local owned video/image sources into an H.264,
stereo 48-kHz AAC MP4. Its caller supplies explicit `Limits`: dimensions, allowed
rational frame rates, clip count, duration and audio gain bounds. The mechanism
contains no product entitlement, pricing, credits, tenant policy or persisted jobs.
Each call owns source buffers, captures an immutable composition, stages sources
and a validated filtergraph in a mode-0700 attempt directory, and removes that
attempt on success, error or cancellation. Sources and graph files are 0600.
Operator-supplied tools never receive source URLs or user-selected paths.
Source and graph writes await the file buffer flush before a probe or encoder
receives the path. This makes queued bytes visible to the separately opening
process and surfaces deferred write errors; it does not require disk fsync for
transient scratch files.

The existing owned `render` entry point remains available. The additive
`render_refs` entry point accepts `SourceRef` buffers borrowed for the complete
render lifetime, so repeated clips can reuse verified bytes without copying a
large source buffer. It preserves clip order, source staging, validation,
command behavior and attempt cleanup. Borrowing grants no source authority.

The output contract is `bytes`, `mimeType: video/mp4`, `width`, `height` and
`durationSeconds`. Native callers consume `Rendered` directly; `to_json` exposes
byte arrays for differential qualification. `Composition::capture` and `compile`
provide the same pure graph used by rendering, with source-audio presence supplied
by a callback. The graph normalizes frame rate, aspect ratio, SDR Rec.709 raster
geometry, trim boundaries, gain and exact silence/sample lengths before concat.
Existing field admission, exact JSON float parsing, six-place frame-time rounding and command argument
behavior are preserved by the compatibility mechanism. Optional legacy output
fields are not silently normalized; an invalid executable output still fails.

`SequenceTools` is an injectable command port. `NativeSequenceTools` executes
trusted operator paths directly, with no shell or download. The host supplies a
positive timeout and must qualify the binaries and their dependencies. Each pipe
is bounded to 1 MiB and drained concurrently by the shared
[`bounded_process` supervisor](PROCESSES.md). Failures preserve bounded stderr;
timeout and cancellation kill the process. FFmpeg first receives its graph through
`-/filter_complex`; the legacy `-filter_complex_script` retry is allowed only for
the exact argument-parser rejection and an absent output. Existing output prevents
retry, including after ambiguous command failure. Final output size, video geometry
and duration are checked before bytes are returned. The native command contract
uses a fixed local protocol/container allowlist.

A configured host must still admit source ownership, source byte/storage budgets,
permissions, reservations and current policy before constructing a render request.
This library grants no asset access, writes no durable state and cannot prove a
whole worker, product factory or deployment ready. Its local files are transient;
callers own durable job retries, output acceptance and immutable usage evidence.
Browser/build tools and the Node oracle remain separate from the Rust runtime.

Qualification runs actual Rust commands with locally generated media:

```sh
export TEST_FFMPEG_PATH=/absolute/reviewed/ffmpeg
export TEST_FFPROBE_PATH=/absolute/reviewed/ffprobe
cargo +1.100.0 test --locked --manifest-path rust/adapters/media-ffmpeg/Cargo.toml
node scripts/verify-sequence-native.mjs
```

The native smoke suite fully decodes every accepted MP4 with a separate FFmpeg
invocation and inspects audio/video streams. Command-port fixtures additionally
check full graph/argument bytes, fallback fences, source/graph modes, cleanup and
errors. The downstream compatibility work must compare the actual retained Node
compiler/renderer and bind the reviewed Rust source pin, its injected policy and
packaged tools into the real worker. No consumer pins or Node exports change here.
