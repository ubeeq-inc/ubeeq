import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(
  process.env.IMAGE_PUBLISHING_REFERENCE_PACKAGE ??
    new URL("../../../../adapters/media-sharp/package.json", import.meta.url),
);
const sharp = require("sharp");
const library = require.resolve(
  `@img/sharp-libvips-${process.platform}-${process.arch}/binary`,
);
const versions = require(
  `@img/sharp-libvips-${process.platform}-${process.arch}/versions`,
);
const hash = (b) => createHash("sha256").update(b).digest("hex");
const cases = [],
  expected = [];
// Use the installed Sharp build as an independent reference for generated
// test images. Check hashes of encoded bytes, not just their dimensions.
function pixels(channels = 3, width = 96, height = 64, pageHeight) {
  let n = 0x8ef82301;
  const buffer = Buffer.alloc(width * height * channels);
  for (let i = 0; i < buffer.length; i++) {
    n = (Math.imul(n, 1664525) + 1013904223) >>> 0;
    buffer[i] = n >>> 24;
  }
  return sharp(buffer, {
    raw: { width, height, channels, ...(pageHeight ? { pageHeight } : {}) },
  });
}

async function reference(source, r, maximum) {
  const meta = await sharp(source, { animated: true }).metadata();
  const rotated = [5, 6, 7, 8].includes(meta.orientation);
  const first = meta.pageHeight || meta.height;
  const width = rotated ? first : meta.width,
    height = rotated ? meta.width : first;
  const scale = Math.min(
    1,
    (r.exact?.[0] ?? r.maxWidth ?? width) / width,
    (r.exact?.[1] ?? r.maxHeight ?? height) / height,
  );
  if (
    source.length <= maximum &&
    scale === 1 &&
    (!r.format || r.format === meta.format)
  )
    return {
      width,
      height,
      mimeType: "image/" + meta.format,
      changed: false,
      sha256: hash(source),
      size: source.length,
    };
  const format = r.format ?? (meta.hasAlpha ? "png" : "jpeg");
  const qualitySteps =
    format === "png" || (format === "webp" && meta.hasAlpha)
      ? [100]
      : [92, 86, 80];
  for (let i = 0; i < (r.exact ? 1 : 16); ++i) {
    const factor = scale * Math.pow(0.82, i);
    const target = [width, height].map((n) =>
      Math.max(1, Math.floor(n * factor)),
    );
    for (const quality of qualitySteps) {
      const resized = sharp(source)
        .rotate()
        .resize(...target, { fit: "inside", withoutEnlargement: true })
        .toColourspace("srgb");
      const output =
        format === "png"
          ? resized.png({ compressionLevel: 9 })
          : format === "webp"
            ? resized.webp({ quality, lossless: meta.hasAlpha })
            : resized.jpeg({ quality, mozjpeg: true });
      const { data, info } = await output.toBuffer({ resolveWithObject: true });
      if (data.length <= maximum)
        return {
          width: info.width,
          height: info.height,
          mimeType: "image/" + format,
          changed: true,
          sha256: hash(data),
          size: data.length,
        };
    }
    if (Math.max(...target) <= 256) break;
  }
  throw Error("Reference could not fit image");
}

async function check(id, bytes, publishing = {}, maxOutputBytes = 1024 * 1024) {
  const result = await reference(bytes, publishing, maxOutputBytes);
  cases.push({ id, bytes: [...bytes], publishing, maxOutputBytes });
  expected.push({ id, ok: true, ...result });
  return result;
}
function deny(id, bytes, publishing = {}, limits = {}) {
  cases.push({ id, bytes: [...bytes], publishing, ...limits });
  expected.push({ id, ok: false });
}

for (const format of ["jpeg", "webp", "png"]) {
  const bytes = await pixels().toFormat(format).toBuffer();
  const oriented = await pixels()
    .withMetadata({ orientation: 6 })
    .toFormat(format)
    .toBuffer();
  await check(format + " pass", bytes, {}, bytes.length);
  await check(format + " oriented pass", oriented);
  await check(format + " rotated and resized", oriented, { maxHeight: 43 });
  await check(format + " exact", bytes, { exact: [48, 32] });
  await check(format + " to WebP", bytes, { format: "webp", maxWidth: 75 });
  await check(format + " to PNG", bytes, { format: "png", maxWidth: 39 });
}
const alpha = await pixels(4).png().toBuffer();
const still = await pixels().png().toBuffer();
await check("keep alpha", alpha, { maxWidth: 64 });
await check("lossless alpha", alpha, { format: "webp" });
await check(
  "opaque alpha to JPEG",
  await pixels().ensureAlpha().png().toBuffer(),
  { format: "jpeg" },
);
await check("greyscale", await pixels().toColourspace("b-w").png().toBuffer(), {
  maxWidth: 41,
});
const first = await check("JPEG quality 92", still, { format: "jpeg" });
const smaller = await check("JPEG retry", still, {}, first.size - 1);
assert(smaller.size < first.size && smaller.width === first.width);
const wide = await pixels(3, 380, 83).png().toBuffer();
const reduced = await check("smaller geometry", wide, {}, 13000);
assert(reduced.width < 380);
const wideAlpha = await pixels(4, 380, 83).png().toBuffer();
assert((await check("smaller with alpha", wideAlpha, {}, 89000)).width < 380);
for (const format of ["gif", "webp"]) {
  const animation = await pixels(4, 32, 66, 33).toFormat(format).toBuffer();
  assert.equal(
    (await sharp(animation, { animated: true }).metadata()).pages,
    2,
  );
  await check(format + " animation unaltered", animation);
  deny(
    format + " no flatten",
    animation,
    {},
    { maxOutputBytes: animation.length - 1 },
  );
  deny(format + " per-page budget", animation, {}, { maxPages: 1 });
  deny(
    format + " total pixel budget",
    animation,
    {},
    { maxInputPixels: 32 * 66 - 1 },
  );
}
deny("source limit", still, {}, { maxSourceBytes: still.length - 1 });
deny("invalid size", still, { maxWidth: 0 });
deny("aspect", still, { exact: [48, 31] });
deny("enlargement", still, { exact: [192, 128] });
deny("output pixel limit", still, {}, { maxOutputPixels: 100 });
deny("unsatisfiable bytes", still, {}, { maxOutputBytes: 1 });
deny("no colour behind alpha", alpha, { format: "jpeg" });
deny("truncated image", still.subarray(0, still.length / 2));
deny("unknown format", Buffer.from("invalid"));

const root = fileURLToPath(new URL("../../../../", import.meta.url));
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
      root + "rust/adapters/media-image/Cargo.toml",
      "--features",
      "vips",
      "--bin",
      "svg-raster-parity",
    ],
    {
      encoding: "utf8",
      input: JSON.stringify({
        library,
        sha256: hash(readFileSync(library)),
        vipsVersion: versions.vips,
        rsvgVersion: versions.rsvg.split(".").map(Number),
        cases,
      }),
      maxBuffer: 128 * 1024 * 1024,
      timeout: 600000,
    },
  ),
);

assert.equal(actual.length, expected.length);
// Check the typed constraint independently of the diagnostic text. A
// malformed stream or a lower-level verification failure stays unclassified.
const constraints = new Map([
  ["source limit", "InvalidBudget"],
  ["invalid size", "InvalidDimensions"],
  ["aspect", "ExactSize"],
  ["enlargement", "ExactSize"],
  ["output pixel limit", "PixelBudget"],
  ["unsatisfiable bytes", "ByteBudget"],
  ["no colour behind alpha", "Transparency"],
  ["gif no flatten", "Animation"],
  ["webp no flatten", "Animation"],
]);
let mismatches = 0;
for (const [i, exp] of expected.entries()) {
  const result = actual[i];
  try {
    if (exp.ok) assert.deepEqual(result, exp);
    else {
      assert(result.id === exp.id && !result.ok && !!result.error);
      assert.equal(result.fitRejection, constraints.get(exp.id), exp.id);
    }
  } catch {
    console.error({ expected: exp, actual: result });
    mismatches++;
  }
}
assert.equal(mismatches, 0);
console.log(
  JSON.stringify({
    cases: cases.length,
    changed: expected.filter((v) => v.changed).length,
    rejections: expected.filter((v) => !v.ok).length,
  }),
);
