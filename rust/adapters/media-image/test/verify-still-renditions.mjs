// Image geometry and bytes are tested against the pinned native library.
// No network, asset catalogue or external storage.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
const require = createRequire(
  process.env.SVG_RASTER_REFERENCE_PACKAGE ??
    new URL("../../../../adapters/media-sharp/package.json", import.meta.url),
);
const sharp = require("sharp");
const platform = "@img/sharp-libvips-" + process.platform + "-" + process.arch;
const library = require.resolve(platform + "/binary"),
  versions = require(platform + "/versions");
const hash = (b) => createHash("sha256").update(b).digest("hex");
const cases = [],
  expected = [];
async function source(format, orientation = 1) {
  const width = 131,
    height = 97,
    channels = format === "jpeg" ? 3 : 4;
  const bytes = Buffer.alloc(width * height * channels);
  for (let i = 0; i < bytes.length; i++)
    bytes[i] = (i * 17 + Math.floor(i / 19) * 7 + (i % 11) * 19) % 256;
  let image = sharp(bytes, { raw: { width, height, channels } });
  if (orientation !== 1) image = image.withMetadata({ orientation });
  return image[format]().toBuffer();
}
const inputs = [];
for (const format of ["png", "jpeg", "webp", "avif", "tiff"])
  inputs.push([format, await source(format)]);
inputs.push([
  "grey",
  await sharp(inputs[0][1]).removeAlpha().toColourspace("b-w").png().toBuffer(),
]);
inputs.push([
  "grey-alpha",
  await sharp(inputs[0][1]).toColourspace("b-w").png().toBuffer(),
]);
for (const orientation of [2, 3, 4, 5, 6, 7, 8])
  inputs.push([
    "orientation-" + orientation,
    await source("jpeg", orientation),
  ]);
// Keep the decoder sequential until the orientation step has to revisit
// an earlier scanline. Exercise the exact-size and overlay paths too.
inputs.push([
  "large-oriented-png",
  await sharp({
    create: { width: 1213, height: 1057, channels: 4, background: "#2468ac80" },
  })
    .withMetadata({ orientation: 8 })
    .png()
    .toBuffer(),
]);
const limits = { limitInputPixels: 100_000_000 };
async function reference(c) {
  const resized = await sharp(Buffer.from(c.bytes), limits)
    .rotate()
    .resize(c.width, c.height, { fit: "fill", kernel: "lanczos3" })
    .toColourspace("srgb")
    .png()
    .toBuffer();
  const image = sharp(resized);
  if (c.overlay)
    image.composite([{ input: Buffer.from(c.overlay), left: 0, top: 0 }]);
  if (c.format === "webp")
    return image.webp({ quality: c.quality, effort: 4 }).toBuffer();
  const {
    data,
    info: { width, height, channels },
  } = await image.raw().toBuffer({ resolveWithObject: true });
  const png = await sharp(data, { raw: { width, height, channels } })
    .png({
      compressionLevel: c.compressionLevel,
      adaptiveFiltering: true,
      palette: false,
    })
    .toBuffer();
  assert.deepEqual(await sharp(png).raw().toBuffer(), data);
  return png;
}
for (const [kind, input] of inputs) {
  const header = await sharp(input).metadata();
  const rotated = header.orientation >= 5;
  const original = rotated
    ? [header.height, header.width]
    : [header.width, header.height];
  for (const [width, height] of [original, [43, 31], [17, 19]]) {
    const overlay = await sharp({
      create: {
        width,
        height,
        channels: 4,
        background: { r: 31, g: 78, b: 88, alpha: 0.4 },
      },
    })
      .png()
      .toBuffer();
    for (const format of ["png", "webp"])
      for (const composite of [false, true]) {
        const id = [kind, width, height, format, composite].join("-");
        const c = {
          id,
          fit: "exact",
          format,
          width,
          height,
          bytes: [...input],
          compressionLevel: 9,
          quality: 85,
          ...(composite ? { overlay: [...overlay] } : {}),
        };
        const bytes = await reference(c);
        cases.push(c);
        expected.push({
          id,
          ok: true,
          width,
          height,
          bytes: [...bytes],
          sha256: hash(bytes),
          mimeType: "image/" + format,
        });
      }
  }
}
// Equal-axis resize exercises the native JPEG and WebP decoder shrink paths.
for (const format of ["jpeg", "webp"]) {
  const bytes = await sharp(inputs[0][1])
    .resize(128, 80, { fit: "fill" })
    [format]()
    .toBuffer();
  for (const factor of [2, 4, 8, 16]) {
    const width = 128 / factor,
      height = 80 / factor,
      id = format + "-shrink-" + factor;
    const c = {
      id,
      fit: "exact",
      format: "png",
      width,
      height,
      bytes: [...bytes],
      compressionLevel: 9,
    };
    const output = await reference(c);
    cases.push(c);
    expected.push({
      id,
      ok: true,
      width,
      height,
      bytes: [...output],
      sha256: hash(output),
      mimeType: "image/png",
    });
  }
}
const small = cases.find((c) => c.id === "png-43-31-png-false");
const frame = "2c0000000001000100000202440100";
const animated = Buffer.from(
  "47494638396101000100800000000000ffffff21f904000a000000" +
    frame +
    "21f904000a000000" +
    frame.replace("4401", "4c01") +
    "3b",
  "hex",
);
assert.equal((await sharp(animated, { animated: true }).metadata()).pages, 2);
const totalRenders = cases.length;
for (const [id, bytes] of [
  ["gif", animated],
  ["webp", await sharp(animated, { animated: true }).webp().toBuffer()],
]) {
  const image = sharp(bytes, { animated: true });
  const { width, height, pages } = await image.metadata();
  assert.equal(pages, 2);
  await image.stats();
  cases.push({ id, maxPages: 2, bytes: [...bytes] });
  expected.push({
    id,
    ok: true,
    width,
    height: height / pages,
    pages,
    pixels: width * height,
  });
}
const invalid = [
  { id: "frame-budget", maxPages: 1, bytes: [...animated] },
  {
    id: "total-pixel-budget",
    maxPages: 2,
    maxInputPixels: 1,
    bytes: [...animated],
  },
  { id: "source-budget", maxSourceBytes: 1 },
  { id: "input-pixels", maxInputPixels: 10 },
  { id: "output-pixels", maxOutputPixels: 20 },
  { id: "output-bytes", maxOutputBytes: 2 },
  { id: "empty-height", height: 0 },
  { id: "enlargement", width: 132 },
  { id: "compression", compressionLevel: 10 },
  { id: "quality", format: "webp", quality: 101 },
  { id: "wrong-size-overlay", overlay: cases[0].bytes },
  { id: "non-png-overlay", overlay: cases[14].bytes },
  {
    id: "truncated",
    bytes: small.bytes.slice(0, Math.floor(small.bytes.length / 2)),
  },
  { id: "animation", width: 1, height: 1, bytes: [...animated] },
].map((change) => ({ ...small, ...change }));
const failures = [],
  verified = [];
const all = [...cases, ...invalid];
for (let start = 0; start < all.length; start += 24) {
  const batch = all.slice(start, start + 24);
  const actual = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "run",
        "--locked",
        "--offline",
        "--quiet",
        "--manifest-path",
        "rust/adapters/media-image/Cargo.toml",
        "--features",
        "vips",
        "--bin",
        "svg-raster-parity",
      ],
      {
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
        timeout: 600000,
        input: JSON.stringify({
          library,
          sha256: hash(readFileSync(library)),
          vipsVersion: versions.vips,
          rsvgVersion: versions.rsvg.split(".").map(Number),
          cases: batch,
        }),
      },
    ),
  );
  assert.equal(actual.length, batch.length);
  for (const [i, row] of actual.entries()) {
    const want = expected[start + i];
    assert.equal(row.id, batch[i].id);
    if (!want) {
      if (row.ok !== false) failures.push([row.id, "accepted invalid input"]);
      continue;
    }
    try {
      assert.deepEqual(row, want);
      verified.push({
        id: row.id,
        inputSha256: hash(Buffer.from(batch[i].bytes)),
        overlaySha256: batch[i].overlay
          ? hash(Buffer.from(batch[i].overlay))
          : undefined,
        width: row.width,
        height: row.height,
        pages: row.pages,
        pixels: row.pixels,
        nativeSha256: row.sha256,
        referenceSha256: want.sha256,
      });
    } catch {
      failures.push([
        row.id,
        row.error ?? row.sha256?.slice(0, 12),
        want.sha256?.slice(0, 12) ?? want,
      ]);
    }
  }
}
if (failures.length) {
  console.error(JSON.stringify(failures));
  throw Error(failures.length + " exact rendition mismatches");
}
if (process.env.STILL_RENDITION_RECEIPT) {
  writeFileSync(
    process.env.STILL_RENDITION_RECEIPT,
    JSON.stringify(
      {
        schemaVersion: 1,
        librarySha256: hash(readFileSync(library)),
        sharp: sharp.versions.sharp,
        vips: versions.vips,
        comparisonSha256: hash(readFileSync(new URL(import.meta.url))),
        verified,
        rejected: invalid.map((c) => c.id),
      },
      null,
      2,
    ) + "\n",
  );
}
console.log(
  totalRenders +
    " exact native renditions matched Sharp byte for byte. " +
    (cases.length - totalRenders) +
    " animations verified. " +
    invalid.length +
    " invalid or oversized requests rejected.",
);
