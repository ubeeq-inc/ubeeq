// Use only generated local images. The reference is the published Sharp
// adapter, including its default raw crop coordinates and JPEG encoder.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { renderImageRendition } from "@ubeeq/media-sharp";

const require = createRequire(
  new URL("../../../../adapters/media-sharp/package.json", import.meta.url),
);
const sharp = require("sharp");
const binary = "@img/sharp-libvips-" + process.platform + "-" + process.arch;
const library = require.resolve(binary + "/binary");
const versions = require(binary + "/versions");
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
function pattern(channels = 3, width = 93, height = 61, pageHeight) {
  const pixels = Buffer.alloc(width * height * channels);
  let n = 17;
  for (let i = 0; i < pixels.length; i++) {
    n = (Math.imul(n, 1664525) + 1013904223) >>> 0;
    pixels[i] = n >>> 24;
  }
  return sharp(pixels, {
    raw: { width, height, channels, ...(pageHeight ? { pageHeight } : {}) },
  });
}

const cases = [],
  expected = [];
const base = {
  rawSize: [93, 61],
  crop: [8, 7, 79, 48],
  quality: 82,
  width: 31,
  height: 22,
  maxPages: 1,
};
function add(id, bytes, change = {}, limits = {}) {
  const rawCrop = { ...base, ...change };
  cases.push({ id, bytes: [...bytes], rawCrop, ...limits });
  return rawCrop;
}
async function compare(id, bytes, change = {}, limits = {}) {
  const {
    crop: [x, y, w, h],
    width,
    height,
    quality,
  } = add(id, bytes, change, limits);
  const output = await renderImageRendition(bytes, {
    crop: { x, y, width: w, height: h },
    width,
    height,
    quality,
  });
  expected.push({
    id,
    ok: true,
    width,
    height,
    mimeType: "image/jpeg",
    sha256: hash(output),
  });
}
function reject(id, bytes, change, limits) {
  add(id, bytes, change, limits);
  expected.push({ id, ok: false });
}

const png = await pattern().png().toBuffer();
const rgba = await pattern(4).png().toBuffer();
const jpeg = await pattern().jpeg().toBuffer();
for (const [name, bytes] of Object.entries({
  png,
  rgba,
  jpeg,
  webp: await pattern(4).webp().toBuffer(),
  gif: await pattern().gif().toBuffer(),
  gray: await pattern().greyscale().png().toBuffer(),
  avif: await pattern().avif().toBuffer(),
})) {
  await compare(name + " wide", bytes, { width: 55, height: 19 });
  await compare(name + " tall", bytes, { height: 57, width: 31, quality: 94 });
  await compare(name + " enlarge", bytes, {
    crop: [65, 33, 28, 28],
    width: 91,
    height: 91,
    repeat: true,
  });
}
for (const orientation of [2, 3, 5, 6, 7, 8]) {
  const rotated = await pattern()
    .withMetadata({ orientation })
    .jpeg()
    .toBuffer();
  await compare("encoded pixels " + orientation, rotated, {
    crop: [63, 12, 30, 35],
    height: 36,
    width: 21,
  });
}
await compare(
  "exact",
  rgba,
  { width: 79, height: 48, quality: 1 },
  { maxOutputPixels: 79 * 48 },
);
await compare("last pixel", png, {
  crop: [92, 60, 1, 1],
  width: 3,
  height: 2,
  quality: 100,
});
await compare(
  "jpeg large shrink",
  await pattern(3, 451, 281).jpeg().toBuffer(),
  { rawSize: [451, 281], crop: [1, 2, 445, 267], width: 31, height: 18 },
);
await compare(
  "exact budgets",
  png,
  { crop: [0, 0, 93, 61], width: 93, height: 61 },
  {
    maxInputPixels: 93 * 61,
    maxOutputPixels: 93 * 61,
    maxSourceBytes: png.length,
  },
);
const animation = await pattern(4, 93, 122, 61).gif().toBuffer();
assert.equal((await sharp(animation, { animated: true }).metadata()).pages, 2);
await compare("first frame", animation, { maxPages: 2 });
reject("animation not requested", animation);
reject(
  "combined input budget",
  animation,
  { maxPages: 2 },
  { maxInputPixels: 93 * 61 * 2 - 1 },
);
reject("frame budget", jpeg, { maxPages: 0 });
reject("invalid bytes", Buffer.from("not an image"));
reject("truncated", jpeg.subarray(0, jpeg.length / 2));
reject("bad container", Buffer.from('<svg width="12" height="12"></svg>'));
for (const [id, crop] of Object.entries({
  empty: [0, 0, 0, 2],
  negative: [-1, 0, 2, 2],
  fraction: [0, 0.2, 2, 2],
  right: [92, 0, 2, 2],
  bottom: [0, 59, 2, 3],
  overflow: [4294967295, 0, 10, 1],
}))
  reject(id, png, { crop });
for (const [id, change] of Object.entries({
  "invalid height": { height: 0 },
  "quality zero": { quality: 0 },
  "quality high": { quality: 101 },
}))
  reject(id, png, change);
reject("source bytes", png, {}, { maxSourceBytes: png.length - 1 });
reject("input pixels", png, {}, { maxInputPixels: 93 * 61 - 1 });
reject("output bytes", png, {}, { maxOutputBytes: 1 });
reject("output pixels", rgba, {}, { maxOutputPixels: 2 });
reject(
  "intermediate pixels",
  png,
  { crop: [0, 0, 1, 61], width: 100, height: 10 },
  { maxOutputPixels: 2000 },
);

// Compare all bytes, including the one-pixel alignment for odd margins.
const padding = [18, 30, 44];
async function contain(id, bytes, patch = {}, limits = {}) {
  const {
    width,
    height,
    quality,
    padding: [r, g, b],
  } = add(
    id,
    bytes,
    {
      padding,
      repeat: true,
      ...patch,
    },
    limits,
  );
  const background = { r, g, b };
  const output = await sharp(bytes)
    .rotate()
    .resize(width, height, { fit: "contain", background })
    .flatten({ background })
    .jpeg({ quality })
    .toBuffer();
  expected.push({
    id,
    ok: true,
    width,
    height,
    mimeType: "image/jpeg",
    sha256: hash(output),
  });
}
for (const [name, bytes] of Object.entries({
  png,
  rgba,
  jpeg,
  webp: await pattern(4).webp().toBuffer(),
  gray: await pattern().greyscale().png().toBuffer(),
})) {
  await contain(name + " horizontal padding", bytes, { width: 62, height: 21 });
  await contain(name + " vertical padding", bytes, { width: 37, height: 32 });
  await contain(name + " enlarged", bytes, {
    width: 207,
    height: 191,
    quality: 85,
  });
}
for (const orientation of [2, 3, 5, 6, 7, 8]) {
  const bytes = await pattern().withMetadata({ orientation }).jpeg().toBuffer();
  await contain("oriented " + orientation, bytes, { width: 56, height: 34 });
}
await contain("padded shrink", await pattern(3, 451, 281).jpeg().toBuffer(), {
  rawSize: [451, 281],
  width: 40,
  height: 29,
});
await contain(
  "no margins",
  rgba,
  { width: 93, height: 61, quality: 89 },
  { maxOutputPixels: 93 * 61 },
);
await contain("single-pixel source", await pattern(4, 1, 1).png().toBuffer(), {
  rawSize: [1, 1],
  width: 53,
  height: 14,
});
reject(
  "padded output pixels",
  png,
  { padding, width: 64, height: 64 },
  { maxOutputPixels: 4095 },
);
reject("padded byte budget", png, { padding }, { maxOutputBytes: 10 });
reject(
  "padded source budget",
  png,
  { padding },
  { maxSourceBytes: png.length - 1 },
);
reject("padded quality", png, { padding, quality: 101 });
reject("padded animation", animation, { padding });

async function comparePng(id, bytes, patch) {
  const {
    crop: [left, top, w, h],
    width,
    height,
    padding: colour,
  } = add(id, bytes, { png: true, repeat: true, ...patch });
  const oriented = await sharp(bytes).rotate().png().toBuffer();
  const input = sharp(oriented);
  const output = await (
    colour
      ? input.resize(width, height, {
          fit: "contain",
          background: { r: colour[0], g: colour[1], b: colour[2] },
        })
      : input.extract({ left, top, width: w, height: h }).resize(width, height)
  )
    .png()
    .toBuffer();
  expected.push({
    id,
    ok: true,
    width,
    height,
    mimeType: "image/png",
    sha256: hash(output),
  });
}

for (const [name, bytes] of Object.entries({
  png,
  rgba,
  jpeg,
  webp: await pattern(4).webp().toBuffer(),
})) {
  await comparePng(name + " selected png", bytes, {});
  await comparePng(name + " enlarged png", bytes, { width: 114, height: 102 });
  await comparePng(name + " horizontal png padding", bytes, {
    padding,
    width: 62,
    height: 21,
  });
  await comparePng(name + " vertical png padding", bytes, {
    padding,
    width: 37,
    height: 32,
  });
}
for (const orientation of [2, 3, 4, 5, 6, 7, 8]) {
  const image = await pattern(4).withMetadata({ orientation }).png().toBuffer();
  await comparePng("selected png orientation " + orientation, image, {
    crop: orientation >= 5 ? [7, 10, 46, 76] : base.crop,
  });
  await comparePng("padded png orientation " + orientation, image, { padding });
}
const turned = await pattern()
  .withMetadata({ orientation: 6 })
  .png()
  .toBuffer();
reject("selection outside oriented frame", turned, { png: true });
reject("PNG crop pixel limit", rgba, { png: true }, { maxOutputPixels: 50 });
reject("PNG crop byte limit", png, { png: true }, { maxOutputBytes: 8 });
reject(
  "PNG padded byte limit",
  rgba,
  { padding, png: true },
  { maxOutputBytes: 8 },
);
reject(
  "PNG padded pixel limit",
  png,
  { padding, png: true },
  { maxOutputPixels: 12 },
);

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
      fileURLToPath(new URL("../Cargo.toml", import.meta.url)),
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
let failed = 0;
for (const [i, want] of expected.entries()) {
  const { bytes, ...result } = actual[i];
  try {
    if (want.ok) {
      assert.deepEqual(result, want);
      assert.equal(hash(Buffer.from(bytes)), want.sha256);
    } else assert(result.id === want.id && !result.ok && !!result.error);
  } catch {
    console.error({ want, result });
    failed++;
  }
}
assert.equal(failed, 0);
const matched = expected.filter((r) => r.ok).length;
console.log(
  "Verified " +
    matched +
    " byte-exact cropped or padded PNGs and JPEGs and " +
    (expected.length - matched) +
    " rejected inputs.",
);
