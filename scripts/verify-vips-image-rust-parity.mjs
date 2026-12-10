import assert from "node:assert/strict";
import { readFileSync, writeFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";
import { execFileSync } from "node:child_process";
import sharp from "sharp";
import { SharpImageRenditionProcessor } from "../adapters/media-sharp/dist/index.js";
const library = process.env.UBEEQ_VIPS_LIBRARY;
assert.ok(
  library && isAbsolute(library),
  "An explicit qualified UBEEQ_VIPS_LIBRARY path is required.",
);
const require = createRequire(import.meta.url);
const nativePackage = `@img/sharp-libvips-${process.platform}-${process.arch}`;
// This qualification deliberately tests the reviewed npm-lockfile build. Custom
// native artifacts require their own trusted SBOM and separate qualification.
assert.equal(
  realpathSync(library),
  realpathSync(require.resolve(`${nativePackage}/binary`)),
  "Qualification requires the lockfile native library used by the Sharp oracle.",
);
const nativeVersions = require(`${nativePackage}/versions`);
assert.equal(nativeVersions.vips, sharp.versions.vips);
assert.equal(nativeVersions.rsvg, sharp.versions.rsvg);

const cases = [],
  node = [];
async function add(id, source, options = {}, change = {}, expectedOk = true) {
  const input = {
    assetId: "fixture-asset",
    sourceVersionId: "source:v1",
    contentType: "image/png",
    bytes: [...source],
    ...change,
  };
  let row;
  try {
    const processor = new SharpImageRenditionProcessor(options);
    const result = await processor.process({
      ...input,
      source: Uint8Array.from(input.bytes),
    });
    row = {
      ok: true,
      result: JSON.parse(
        JSON.stringify({
          ...result,
          renditions: result.renditions.map((r) => ({
            ...r,
            body: [...r.body],
          })),
        }),
      ),
    };
  } catch (error) {
    row = { ok: false, diagnostic: error.message };
  }
  assert.equal(row.ok, expectedOk, "Actual Sharp admission: " + id);
  cases.push({ id, options, input });
  node.push(row);
}
const raw = (w, h, channels = 3) => {
  const buffer = Buffer.allocUnsafe(w * h * channels);
  for (let n = 0; n < buffer.length; n++)
    buffer[n] = (n * 31 + Math.floor(n / channels / w) * 17) % 256;
  return { buffer, raw: { width: w, height: h, channels } };
};
for (const [width, height] of [
  [17, 11],
  [1, 64],
  [64, 1],
  [1024, 733],
]) {
  const r = raw(width, height),
    png = await sharp(r.buffer, { raw: r.raw }).png().toBuffer();
  await add(`rgb-${width}-${height}`, png, { renditionNames: ["w320"] });
  if (width === 17) {
    await add("rgb-all-recipes", png);
    await add(
      "rgb-crop",
      png,
      { renditionNames: ["square256", "w320"] },
      { squareCrop: { x: 2.5, y: -2, size: 7.8 } },
    );
  }
  const jpeg = await sharp(r.buffer, { raw: r.raw })
    .jpeg({ quality: 91 })
    .toBuffer();
  await add(
    `jpeg-${width}-${height}`,
    jpeg,
    { renditionNames: ["w320"] },
    { contentType: "image/jpeg" },
  );
}
const r = raw(33, 23, 4),
  png = await sharp(r.buffer, { raw: r.raw }).png().toBuffer();
await add("alpha-all-recipes", png);
for (const format of ["webp", "tiff", "gif", "avif"]) {
  const bytes = await sharp(r.buffer, { raw: r.raw })[format]().toBuffer();
  await add(
    format,
    bytes,
    { renditionNames: ["w320", "square256"] },
    { contentType: `image/${format}` },
  );
}
for (const [w, h] of [
  [33, 17],
  [2000, 700],
]) {
  const svg = Buffer.from(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="100%" height="100%" fill="#1b67b9"/><circle cx="15" cy="8" r="7" fill="#ffbb22"/></svg>`,
  );
  await add(
    "svg-" + w,
    svg,
    { renditionNames: ["w320", "square256"] },
    { contentType: "image/svg+xml" },
  );
}
const rgb = raw(17, 11);
for (let orientation = 1; orientation <= 8; orientation++) {
  const jpeg = await sharp(rgb.buffer, { raw: rgb.raw })
    .withMetadata({ orientation })
    .jpeg()
    .toBuffer();
  for (const coordinateSpace of ["raw", "oriented"])
    await add(
      `orientation-${orientation}-${coordinateSpace}`,
      jpeg,
      { renditionNames: ["w320", "square256"], coordinateSpace },
      { contentType: "image/jpeg" },
    );
}

const base = await sharp(rgb.buffer, { raw: rgb.raw }).png().toBuffer();
for (const crop of [
  { x: -100, y: 100, size: -1 },
  { x: 2.9, y: 3.9, size: 0 },
  { x: -0.01, y: 1.99, size: 99 },
  { x: 2, y: 3, size: 4 },
])
  await add(
    "crop-" + JSON.stringify(crop),
    base,
    { renditionNames: ["square256"] },
    { squareCrop: crop },
  );
await add("default-crop", base, {
  renditionNames: ["square256"],
  squareCrop: { x: 2, y: 3, size: 4 },
});
await add(
  "request-overrides-default",
  base,
  { renditionNames: ["square256"], squareCrop: { x: 2, y: 3, size: 4 } },
  { squareCrop: { x: 0, y: 0, size: 2 } },
);
await add(
  "null-request-is-invalid",
  base,
  { renditionNames: ["square256"], squareCrop: { x: 2, y: 3, size: 4 } },
  { squareCrop: null },
  false,
);
for (const [id, options, input] of [
  ["no-renditions", { renditionNames: [] }, {}],
  ["duplicate-renditions", { renditionNames: ["w320", "w320"] }, {}],
  ["unknown-rendition", { renditionNames: ["unknown"] }, {}],
  ["invalid-coordinate", { coordinateSpace: null }, {}],
  ["pixel-budget", { maxInputPixels: 10 }, {}],
  ["source-budget", { maxSourceBytes: 1 }, {}],
  ["output-budget", { maxOutputBytes: 1 }, {}],
  ["partial-output-budget", { maxOutputBytes: 600 }, {}],
  ["zero-budget", { maxInputPixels: 0 }, {}],
  ["null-budget", { maxSourceBytes: null }, {}],
  ["noninteger-budget", { maxOutputBytes: 1.5 }, {}],
  ["null-options", null, {}],
  ["malformed-crop", {}, { squareCrop: { x: 1, size: 1 } }],
  ["array-crop", {}, { squareCrop: [1, 2, 3] }],
  ["default-bad-crop", { squareCrop: {} }, {}],
  ["missing-asset", {}, { assetId: "" }],
  ["missing-version", {}, { sourceVersionId: "" }],
  ["wrong-type", {}, { contentType: "audio/wav" }],
  ["empty-source", {}, { bytes: [] }],
])
  await add(id, base, options, input, false);
await add(
  "declared-image-format-does-not-override-decoder",
  base,
  { renditionNames: ["w320"] },
  { contentType: "image/not-png" },
);
await add(
  "null-crop",
  base,
  { renditionNames: ["square256"] },
  { squareCrop: null },
  false,
);
for (const [w, h] of [
  [1, 2000],
  [2000, 1],
]) {
  const r = raw(w, h);
  for (const format of ["png", "jpeg", "webp"]) {
    const b = await sharp(r.buffer, { raw: r.raw })[format]().toBuffer();
    await add(
      "thin-" + format + w,
      b,
      { renditionNames: ["w320"] },
      { contentType: "image/" + format },
    );
  }
}
const big = raw(1024, 733, 4);
for (const format of ["png", "webp"]) {
  const b = await sharp(big.buffer, { raw: big.raw })[format]().toBuffer();
  await add(
    "alpha-resize-" + format,
    b,
    { renditionNames: ["w320"] },
    { contentType: "image/" + format },
  );
}
const cmyk = await sharp(rgb.buffer, { raw: rgb.raw })
  .toColourspace("cmyk")
  .jpeg()
  .toBuffer();
await add(
  "cmyk-jpeg",
  cmyk,
  { renditionNames: ["w320", "square256"] },
  { contentType: "image/jpeg" },
);
for (const format of ["png", "tiff"]) {
  const b = await sharp(rgb.buffer, { raw: rgb.raw })
    .toColourspace("rgb16")
    [format]()
    .toBuffer();
  await add(
    "rgb16-" + format,
    b,
    { renditionNames: ["w320", "square256"] },
    { contentType: "image/" + format },
  );
}
for (let i = 0; i < 80; i++) {
  const r = raw(13, 9);
  r.buffer.fill((i * 3) % 256);
  const b = await sharp(r.buffer, { raw: r.raw })
    .png({ compressionLevel: 0 })
    .toBuffer();
  await add("cache-ownership-" + i, b, { renditionNames: ["w320"] });
}

for (const width of [640, 800, 960, 1280, 1440, 2240, 2560, 2800, 2880]) {
  const r = raw(width, Math.floor(width * 0.67));
  const b = await sharp(r.buffer, { raw: r.raw })
    .jpeg({ quality: 88 })
    .toBuffer();
  await add(
    "jpeg-preload-" + width,
    b,
    { renditionNames: ["w320"] },
    { contentType: "image/jpeg" },
  );
}
for (const format of ["gif", "webp", "tiff"]) {
  const r = raw(13, 18, 4);
  const b = await sharp(r.buffer, { raw: { ...r.raw, pageHeight: 9 } })
    [format]({ loop: 0, delay: [30, 50] })
    .toBuffer();
  assert.equal(
    (await sharp(b).metadata()).pages,
    2,
    "Generated multi-page source",
  );
  await add(
    "animated-" + format,
    b,
    { renditionNames: ["w320", "square256"] },
    { contentType: "image/" + format },
  );
}
for (const format of ["png", "jpeg", "webp", "gif", "tiff", "avif"]) {
  const b = await sharp(rgb.buffer, { raw: rgb.raw })[format]().toBuffer();
  await add(
    "truncated-" + format,
    b.subarray(0, Math.min(20, b.length)),
    { renditionNames: ["w320"] },
    { contentType: "image/" + format },
    false,
  );
}
await add(
  "opaque-random-invalid-image",
  Buffer.from("synthetic-not-an-image"),
  { renditionNames: ["w320"] },
  {},
  false,
);
await add("default-null-crop", base, {
  renditionNames: ["square256"],
  squareCrop: null,
});
const command = [
  "+1.100.0",
  "run",
  "--quiet",
  "--locked",
  "--offline",
  "--features",
  "vips",
  "--manifest-path",
  "rust/adapters/media-image/Cargo.toml",
  "--bin",
  "vips-parity",
];
const build = {
  library,
  version: sharp.versions.vips,
  rsvgVersion: sharp.versions.rsvg.split(".").map(Number),
  sha256: [...createHash("sha256").update(readFileSync(library)).digest()],
};
const execute = (input) =>
  execFileSync("cargo", command, {
    input: JSON.stringify(input),
    encoding: "utf8",
    maxBuffer: 128 * 1024 * 1024,
    timeout: 600_000,
  });
for (const [id, change] of [
  ["wrong-digest", { sha256: Array(32).fill(0) }],
  ["wrong-runtime-version", { version: "8.18.999" }],
  ["unpatched-vips", { version: "8.18.2" }],
  ["unpatched-svg", { rsvgVersion: [2, 63, 1] }],
  ["relative-library", { library: "unqualified-library.so" }],
]) {
  assert.throws(
    () => execute({ ...build, ...change, cases: [] }),
    "Rejected native build: " + id,
  );
}
for (const parallel of [false, true]) {
  const rust = JSON.parse(execute({ ...build, parallel, cases }));
  assert.equal(rust.length, node.length);
  const failures = [];
  for (let i = 0; i < rust.length; i++) {
    const actual = structuredClone(rust[i]),
      expected = structuredClone(node[i]);
    delete actual.diagnostic;
    delete expected.diagnostic;
    try {
      assert.deepEqual(actual, expected);
    } catch {
      const summary = {
        id: cases[i].id,
        nodeOk: node[i].ok,
        rustOk: rust[i].ok,
        nodeError: node[i].diagnostic,
        rustError: rust[i].diagnostic,
      };
      if (actual.ok && expected.ok) {
        summary.metadata =
          JSON.stringify(actual.result.metadata) ===
          JSON.stringify(expected.result.metadata)
            ? "same"
            : {
                actual: actual.result.metadata,
                expected: expected.result.metadata,
              };
        summary.bodies = actual.result.renditions.map((v, n) => ({
          id: v.id,
          length: v.body.length,
          expectedLength: expected.result.renditions[n]?.body.length,
          equal: Buffer.from(v.body).equals(
            Buffer.from(expected.result.renditions[n]?.body ?? []),
          ),
        }));
      }
      failures.push(summary);
    }
  }
  assert.deepEqual(
    failures,
    [],
    "Actual Sharp/Rust native-libvips image results",
  );
  console.log(
    `${cases.length} actual Sharp/Rust native image cases passed (${parallel ? "four concurrent workers" : "serial"}) with complete byte and metadata equality and independent JPEG decoding.`,
  );
}
console.log("Five invalid native builds rejected before processing.");
// Retain reproducible component evidence without upgrading application readiness.
const sourcePaths = [
  "rust/adapters/media-image/Cargo.toml",
  "rust/adapters/media-image/Cargo.lock",
  "rust/adapters/media-image/src/vips.rs",
  "rust/adapters/media-image/src/vips/native.rs",
  "rust/adapters/media-image/src/bin/vips-parity.rs",
  "scripts/verify-vips-image-rust-parity.mjs",
  "adapters/media-sharp/src/index.ts",
  "adapters/media-sharp/src/rendition-set.ts",
  "adapters/media-sharp/src/rendition.ts",
  "adapters/media-sharp/src/coordinate-space.ts",
  "packages/processing/src/image-crops.ts",
  "package-lock.json",
];
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const receipt = {
  schemaVersion: 1,
  scope: "native-image-rendition-component",
  platform: process.platform,
  architecture: process.arch,
  cases: cases.length,
  executionModes: ["serial", "four-concurrent-workers"],
  invalidBuildCases: 5,
  independentJpegDecode: true,
  fixtureSha256: sha256(JSON.stringify(cases)),
  sourceSha256: Object.fromEntries(
    sourcePaths.map((path) => [path, sha256(readFileSync(path))]),
  ),
  native: {
    sha256: Buffer.from(build.sha256).toString("hex"),
    versions: sharp.versions,
  },
};
if (process.env.UBEEQ_VIPS_PARITY_RECEIPT) {
  assert.ok(isAbsolute(process.env.UBEEQ_VIPS_PARITY_RECEIPT));
  writeFileSync(
    process.env.UBEEQ_VIPS_PARITY_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
    { flag: "wx" },
  );
}
console.log(JSON.stringify(receipt));
