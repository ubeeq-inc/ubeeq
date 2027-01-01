# Rust image adapter

The default `render`/`renditions` modules use Rust decoders and are retained for
existing consumers. Their encoders and resize kernels do not promise Sharp byte
parity. The optional `vips` feature adds `vips::Processor` for the existing
`SharpImageRenditionProcessor` rendition-set contract, without a Node runtime.
It does not change existing APIs, callers, default features or deployment pins.

## Native compatibility

Construct `vips::Processor` with a cloned `Vips` handle and owned JSON options.
The processor owns its configuration and each input buffer; the native GObject
retains the buffer until its final reference, including operation-cache references,
is released. Independent requests may use the shared handle concurrently.
The API is synchronous, CPU-bound work: async hosts should run it on a bounded
blocking executor. A returned error does not imply cancellation of a remote effect.
There are no providers, network calls or persistent state in this adapter.

The feature matches canonical recipe order, raw/oriented EXIF handling, square
crop floor/clamping, first-page decoding, MIME admission with actual buffer format
sniffing, byte/pixel budgets, shrink-on-load, alpha/ICC handling and quality-82
mozjpeg renditions. It returns the original source lineage, metadata and JPEG
bytes. Loader names are admitted using the retained Sharp map. Availability of
individual formats depends on the qualified native build. It must not be inferred
from a filename or claimed MIME type.

`unsafe Vips::load(path, ReviewedBuild)` is a trusted deployment composition API.
It requires an absolute native library path, exact SHA-256, libvips version and
reviewed librsvg dependency version. It checks the bounded regular library file
and digest before loading, then verifies the actual runtime libvips version and,
where exported, librsvg version globals. The patched minima are libvips 8.18.3
and librsvg 2.63.2. The dependency facts must come from a reviewed build/SBOM,
not a client request or an untrusted adjacent JSON file. The caller must qualify
all dynamic dependencies and keep their directories immutable throughout loading
and execution; hashing one DSO cannot authenticate its dependencies or prevent
path replacement. These obligations are the reason the constructor is unsafe.
Only one successful native build may be active per process. Failed loads can be
retried; native libraries stay loaded for process lifetime because native worker
threads and caches may outlive Rust handles. There is no global shutdown call.

The crate includes no native binaries. Hosts must separately package the exact
qualified library, dependencies, notices and required source/relinking materials
under their redistribution terms. The optional compatibility implementation is
Apache-2.0, derived from Sharp; see `NOTICE.Sharp` and `LICENSE.Sharp`. Other
unmarked crate source retains its existing MIT grant; `LICENSE` includes both.

## Qualification

With Node 22.5+, `npm ci`, the processing/media-sharp workspaces built, and the
locked Rust dependencies fetched:

```sh
export UBEEQ_VIPS_LIBRARY=/absolute/path/to/reviewed/libvips-library
cargo +1.100.0 test --locked --all-features --manifest-path rust/adapters/media-image/Cargo.toml
node scripts/verify-vips-image-rust-parity.mjs
```

The verifier uses the exact npm-lockfile native build and actual retained Node
processor as its oracle. Inputs are generated locally; no fixture media or native
binaries are committed. It compares complete JPEG bytes, metadata, source lineage,
measured units and input rejection over 172 cases, both serially and with four
concurrent workers. Every successful Rust JPEG is fully decoded with the separate
Rust JPEG decoder. Five invalid native-build configurations must fail. An optional
absolute `UBEEQ_VIPS_PARITY_RECEIPT` writes a new evidence file with source, fixture
and native-library hashes; CI retains this receipt. This is a component proof,
not complete application or downstream readiness, and authorizes no Node removal.

Commercial must explicitly consume a reviewed Rust source pin and bind this
processor into its real media registry, with its selected recipes and budgets.
Its native artifact and all downstream bootstraps require separate packaging and
behavior qualification. Application deployment remains outside this library work.

## Derivative transforms

The optional `vips::transforms::Processor` accepts owned source bytes, numeric
adjustments, an optional already resolved graphic layer and optional text. It
produces PNG bytes with auto orientation, linear brightness/contrast, automatic
luminance selection, opacity, six positions and tiled protection. Raw pixel
materialization separates adjustments from compositing. Layers share a single
native composite operation. Original bit-depth conversion and decoder
shrink-on-load ordering are preserved.

Construct it with the same reviewed `Vips` handle and explicit source-byte,
pixel and output-byte budgets. Graphic and source bytes must be authorized by
the caller before processing. The renderer does not resolve assets, check
membership or entitlements, publish output or establish a configured host.
Use a bounded blocking executor and retain its slot until native work completes,
including when an awaiting request is cancelled.

`node scripts/verify-image-transforms-rust-parity.mjs` compares complete PNG bytes
and SVG geometry over 168 generated cases, including all positions, mixed layers,
opacity, automatic adjustments, EXIF orientations, ICC profiles, 16-bit input,
alpha and supported still-image formats. Eight additional Rust-only budget
probes check rejection; they are not Node differential cases. Fixtures and output
files stay in temporary storage. `UBEEQ_IMAGE_TRANSFORM_PARITY_RECEIPT` can retain
source, fixture and native-build hashes. CI independently executes this proof.

This is an additive Rust library API. Existing rendition entry points, default
features and downstream pins are unchanged. Downstream runtimes need explicit
reviewed source pins, authorized source/watermark bindings and their own durable
worker and packaged-host qualification before replacing an existing backend.

## Still image preparation

With the `vips` feature enabled, `vips::preparation::prepare` accepts JPEG,
PNG, GIF, WebP and HEIF inputs supported by the loaded codecs. It reads the
first frame, applies orientation and emits sRGB pixels without source metadata.
`Fit::Inside` preserves aspect ratio without enlargement. `Fit::Cover` can
enlarge and crops around the center. `Encoding::PreserveAlpha` selects PNG for
inputs with alpha and JPEG otherwise. `Encoding::Jpeg` composites alpha onto
the supplied RGB background. Set JPEG quality from 1 to 100 and enable
subsampling for 4:2:0 or disable it for 4:4:4.

Use `vips::preparation::prepare_jpeg_preview` for the oriented,
inside-fit progressive JPEG recipe. Pass the image, bounding width and height,
quality from 1 to 100 and the same limits. The encoder uses 4:2:0 chroma
subsampling, optimized scans, trellis quantization and no metadata. It drops
alpha at encoding, so choose `prepare` with an explicit background if the
composite color matters. This first-frame preview does not validate the
remaining frames of an animation.

Supply `raster::Limits` for source bytes, input pixels, intermediate and final
output pixels, and encoded bytes. The output pixel budget includes the full
resized image before cropping. The byte limit is checked after native encoding.
Run this synchronous operation with bounded concurrency on a blocking worker.

EXIF orientations 3 through 8 can request previously decoded rows.
The native adapter uses `vips_image_copy_memory` just before applying those
orientations. Allow memory for the intermediate frame at that stage in
addition to the encoded buffers. Input and resize limits still apply.
Upright images and horizontal reflections keep their sequential read path.

Run `node rust/adapters/media-image/test/verify-preparation.mjs` to compare
encoded bytes and dimensions with Sharp. Set `IMAGE_PREPARATION_RECEIPT` to
save the fixture, source, library and output hashes.

## SVG raster output

The additive `vips::raster::Processor` rasterizes caller-supplied SVG bytes into
PNG, JPEG or WebP. Callers provide target dimensions, density, quality, a reviewed
native handle, and explicit source/input-pixel/output-pixel/encoded-byte budgets.
There is no fixed canvas, font catalogue, product style, asset resolver, quota or
persistent state. Existing rendition and transform entry points keep their
encoding settings; the new JPEG encoder uses ordinary Sharp-compatible settings
rather than changing the existing mozjpeg rendition encoder.

Use `Processor::process_png(bytes, options, level)` to select lossless PNG
compression from 0 through 9. It requires `Format::Png` and applies the same
limits as `process`. The original `process` method keeps PNG level 6. Changing
the level can change the encoded length and checksum.

The processor preserves density and SVG shrink-on-load, centered cover resizing,
alpha/color conversion and the original format settings. Output dimensions are
bounded before rendering. Encoded-byte rejection happens after native encoding;
that limit is not a promise that encoding allocates at most that many bytes.
Caller-generated SVG must refer only to authorized bounded inputs. The adapter
adds no remote resolver or source-ownership evidence. Async hosts must retain a
bounded blocking slot until the native operation ends.

`node rust/adapters/media-image/test/verify-svg-raster.mjs` compares actual Sharp
and Rust output bytes for opaque, transparent, gradient and clipped embedded-image
SVGs, two densities, different target aspect ratios, and all three formats. Each
Rust output is independently decoded. Five separate Rust-only probes check
source, pixel, dimension and encoded-byte rejection without partial output.
`SVG_RASTER_RECEIPT` retains source, fixture, original Sharp and native hashes.
These component proofs do not qualify a product renderer, worker, runtime
lifetime or packaged deployment. Consumers must explicitly pin the reviewed
source and complete those bindings themselves.

`vips::preparation::prepare_webp` accepts owned image bytes, width and
height bounds, quality from 1 through 100, and explicit resource limits.
It applies orientation, preserves alpha and fits the image without enlargement.
Run `node rust/adapters/media-image/test/verify-preparation.mjs` from the
repository root to compare encoded bytes with the locked Sharp build.

### Exact still sizes and frame validation

The optional `vips::rendition` API works with owned bytes and the same
verified library as the SVG adapter. Choose the operation according to the
evidence the caller needs.

- `inspect` returns container format, encoded dimensions per page, orientation
  and page count. A header alone never proves the pixels decode.
- `verify_still` decodes a single frame. `verify_pages` also accepts a frame
  limit and checks that the decoder returned every frame within a combined
  pixel budget. Apply the source byte limit before buffering a remote object.
- `render` resizes a single oriented frame to the requested dimensions,
  without enlargement. It supports an optional matching PNG layer. Select
  WebP quality from 1 to 100 or adaptive PNG compression from 0 to 9.
  The lossless path decodes the result and verifies the raw pixels.

Hosts choose supported input types, layout, overlays and resource limits.
They must independently establish storage version, checksum, ownership,
and valid authority before publishing output. Rendering can use decoder
shrink and does not substitute for full source validation. Keep native
work in a bounded blocking slot for the duration of the call.

Run `node rust/adapters/media-image/test/verify-still-renditions.mjs` for
byte comparisons with Sharp, multi-frame decoding and budget failures.
Set `STILL_RENDITION_RECEIPT` to retain the library and fixture hashes.
These additions do not change stored records or existing encodings.

## Private image previews

Use `vips::preview::render` with verified source bytes and the reviewed
native build. The host chooses the bounding dimensions, blur, processing
budgets and watermark, and runs the processor on a bounded worker pool.

The renderer rejects animated and multi-page images, caps input at
100 million pixels and never enlarges the source. Both dimensions are
optional. The output is an oriented private PNG with the original
metadata removed. If a watermark is required, pass a callback returning
trusted, full-frame PNG bytes or host-generated SVG for the exact output
dimensions. Failure to produce or apply that overlay stops processing.
Never pass client markup or use an unmarked retry after a failure.

The host still owns source custody, permission, object storage and the
binding of a receipt to the source digest, recipe, applied watermark
and renderer version. Store the result privately before recording the
manifest. A successful render grants no delivery rights.

Run `node rust/adapters/media-image/test/verify-preview.mjs` after
installing the workspace dependencies. The comparison checks actual
PNG bytes and dimensions against the installed Sharp build. Set
`IMAGE_PREVIEW_RECEIPT` to write the test results, source digests and
library versions for that platform. Qualify each deployment build
independently.

### Fitting a delivery image

With the `vips` feature, call `vips::publishing::fit` with a reviewed
library, the source bytes, geometry and format requirements, resource
limits and a frame limit. Use the returned dimensions after orientation
and the returned MIME type when constructing the output descriptor.

The adapter decodes the complete input within the supplied budgets.
A JPEG, PNG, WebP or GIF that already fits is returned byte for byte.
This retains any embedded metadata. Use a separate sanitizing step
where metadata must be removed. A GIF or multi-frame file that would
need transformation requires a prepared alternative.

Still-image conversion preserves aspect ratio and never enlarges.
Exact dimensions must fit the original aspect ratio and maximum bounds.
Transparent pixels cannot be converted to JPEG. A failed encode ends
the operation. Only an oversized result can trigger the bounded search
for a smaller encoding or geometry.

A caller handling a rejected fit can use
`error.downcast_ref::<ubeeq_media_image::vips::publishing::FitRejection>()`
to identify a size, format, budget, transparency or animation constraint.
The enum is non-exhaustive. Handle unknown variants and other error
types separately. Never display raw decoder diagnostics to an end user.
The return type of `fit`, the original diagnostic text and all rendering
rules remain unchanged.

Run `node rust/adapters/media-image/test/verify-publishing.mjs` from
the repository root after fetching the locked dependencies. The test
uses synthetic images and compares dimensions, hashes, MIME types,
size and pass-through decisions against the installed Sharp build.

## Cropped and padded JPEG renditions

Use `vips::crop::Source` for a selection saved in the encoded image's
pixel coordinates. Supply a reviewed `Vips`, owned bytes, explicit
`vips::raster::Limits` and a frame limit. Construction verifies every
frame against the combined input pixel limit. Set the frame limit to
one for still images only. If more frames are allowed, the rendition
uses the first frame. The caller checks acceptable formats and owns
authorization and storage.

`Source::header` reports encoded dimensions. Use them with
`crops::square` or `crops::cover` to choose a rectangle.
`Source::cover_jpeg` takes that rectangle, nonzero target dimensions
and quality from 1 through 100. It extracts at full resolution, preserves
the aspect ratio while resizing to cover, centres the final crop, and
encodes a metadata-free JPEG. It can enlarge a selection. It never
applies EXIF orientation or an explicit background fill.

Use `Source::cover_png(crop, target)` for selections made on the oriented
image. Compute the selection against `source.header().oriented_size()`.
Use `Source::contain_png(target, background)` to keep the whole oriented
image and pad with an opaque RGB colour. Both preserve transparency within
the source, enforce the same pixel and encoded byte limits, and return
`image/png`. The JPEG crop contract still uses raw coordinates.

Use `Source::contain_jpeg(target, background, quality)` to display the
whole first frame. This method applies EXIF orientation and preserves
the aspect ratio when shrinking or enlarging the image. Pass an RGB
colour as three bytes. It fills transparent pixels before scaling and
pads the result to the exact target. An odd extra pixel goes on the
right or bottom. Quality must be between 1 and 100. Encoding uses the
standard subsampled JPEG settings. The raw crop method keeps its existing
optimized encoder. Both methods use the same verified source.

Each render checks both the intermediate and final pixel count. The
encoded size limit applies per output after native encoding. Retain
a bounded blocking slot until processing ends and enforce a separate
aggregate byte budget when collecting multiple outputs.

After building the JavaScript workspaces, run
`node rust/adapters/media-image/test/verify-crop.mjs` to compare
generated local inputs with `renderImageRendition` in its raw
coordinate space and cover mode. The same check compares padded results
against Sharp with rotation, contain, flatten and JPEG encoding. It requires
the reviewed native library and locked Rust dependencies.
