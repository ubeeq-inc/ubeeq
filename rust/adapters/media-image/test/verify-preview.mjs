import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(
  process.env.IMAGE_PREVIEW_REFERENCE_PACKAGE ??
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

// Compare the renderer at the exact PNG materialization boundaries used by
// ContentRepresentations. No object store or customer media is involved.
const svg = (w, h) =>
  Buffer.from(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect x="1" y="2" width="7" height="5" fill="#317ab7" opacity="0.6"/><circle cx="5" cy="4" r="4" fill="#733" opacity="0.4"/></svg>`,
  );
async function add(id, source, preview, protection) {
  const metadata = await sharp(source, {
    animated: true,
    limitInputPixels: 100000000,
  }).metadata();
  assert.equal(metadata.pages ?? 1, 1);
  const current = { id, bytes: [...source], preview: { blur: 0, ...preview } };
  const { maxWidth: width, maxHeight: height, blur } = current.preview;
  let pipeline = sharp(source, { limitInputPixels: 100000000 })
    .rotate()
    .resize({ width, height, fit: "inside", withoutEnlargement: true });
  if (blur) pipeline = pipeline.blur(Math.max(0.3, blur));
  let { data, info } = await pipeline
    .png()
    .toBuffer({ resolveWithObject: true });
  if (protection) {
    let input = svg(info.width, info.height);
    if (protection === "png") input = await sharp(input).png().toBuffer();
    current.overlay = [...input];
    data = await sharp(data)
      .composite([{ input, left: 0, top: 0 }])
      .png()
      .toBuffer();
  }
  cases.push(current);
  expected.push({
    id,
    ok: true,
    bytes: [...data],
    sha256: hash(data),
    width: info.width,
    height: info.height,
    mimeType: "image/png",
  });
}
function pattern(channels, opts = {}) {
  const raw = { width: 47, height: 33, channels, ...opts };
  const pixels = Buffer.alloc(raw.width * raw.height * channels);
  for (let i = 0; i < pixels.length; i++)
    pixels[i] =
      (i * 53 + Math.floor(i / 133) * 31 + Math.floor(i / 7) * 5) % 256;
  return sharp(pixels, { raw });
}
for (const channels of [3, 4]) {
  for (const format of ["jpeg", "png", "webp", "avif", "gif", "tiff"]) {
    const source = await pattern(channels).toFormat(format).toBuffer();
    const id = channels + "-" + format + "-";
    await add(id + "inside", source, { maxWidth: 19, maxHeight: 13 });
    await add(id + "width", source, { maxWidth: 16, blur: 0.8 }, "svg");
    await add(id + "height", source, { maxHeight: 16, blur: 0.01 });
    await add(
      id + "no-enlarge",
      source,
      { maxWidth: 10000, blur: 2.25 },
      "png",
    );
  }
}
for (let orientation = 1; orientation <= 8; orientation++) {
  const input = await pattern(3)
    .withMetadata({ orientation })
    .jpeg()
    .toBuffer();
  await add(
    "orientation-" + orientation,
    input,
    { maxWidth: 11, maxHeight: 9, blur: 0.6 },
    "svg",
  );
  await add("single-bound-" + orientation, input, { maxHeight: 7 });
}
await add(
  "large-vertical-flip",
  await sharp({
    create: { width: 1373, height: 1137, channels: 3, background: "#176398" },
  })
    .withMetadata({ orientation: 4 })
    .jpeg()
    .toBuffer(),
  { maxWidth: 1024, blur: 0.6 },
);
const image = await pattern(4).png().toBuffer();
await add("defaults", image, {});
await add("one pixel", image, { maxWidth: 1 });
await add("minimum blur", image, { blur: 0.3 });
await add("max blur", image, { blur: 100, maxWidth: 8 });
await add(
  "monochrome",
  await pattern(1).toColourspace("b-w").png().toBuffer(),
  { maxHeight: 27, blur: 3 },
);
await add(
  "narrow",
  await pattern(4, { width: 1, height: 95 }).png().toBuffer(),
  { maxHeight: 10 },
);
for (const orientation of [2, 5, 6, 7, 8]) {
  const transparent = await pattern(4)
    .withMetadata({ orientation })
    .png()
    .toBuffer();
  await add(
    "alpha-orientation-" + orientation,
    transparent,
    { maxWidth: 17, blur: 1.5 },
    "svg",
  );
}
for (const [width, height] of [
  [701, 163],
  [46, 105],
  [19, 31],
]) {
  const jpeg = await pattern(3, { width, height }).jpeg().toBuffer();
  await add("jpeg-shrink-" + width, jpeg, {
    maxWidth: 9,
    maxHeight: 21,
    blur: 0.7,
  });
}
const count = cases.length;
function deny(id, options) {
  cases.push({
    id,
    bytes: [...image],
    preview: { blur: 0, maxWidth: 19 },
    ...options,
  });
}
for (const format of ["gif", "webp"]) {
  const animation = await pattern(4, { height: 66, pageHeight: 33 })
    .toFormat(format)
    .toBuffer();
  assert.equal(
    (await sharp(animation, { animated: true }).metadata()).pages,
    2,
  );
  deny("animated " + format, { bytes: [...animation] });
}
deny("oversized file", { maxSourceBytes: image.length - 1 });
deny("oversized input", { maxInputPixels: 47 * 33 - 1 });
deny("oversized intermediate", { maxOutputPixels: 10 });
deny("oversized result", { maxOutputBytes: 12 });
deny("bad max width", { preview: { maxWidth: 10001, blur: 0 } });
deny("invalid blur", { preview: { blur: -1 } });
deny("truncated PNG", {
  bytes: [...image.subarray(0, Math.floor(image.length / 2))],
});
deny("no source", { bytes: [] });
deny("not an image", { bytes: [1, 2, 3] });
deny("markup source", { bytes: [...svg(4, 5)] });
deny("watermark could not be loaded", { overlay: [] });
deny("wrong overlay size", { overlay: [...svg(1, 1)] });
deny("untrusted overlay format", {
  overlay: [...(await pattern(3).jpeg().toBuffer())],
});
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

assert.equal(actual.length, cases.length);
const failures = [];
for (const [i, current] of cases.entries()) {
  const result = actual[i];
  assert.equal(result.id, current.id);
  if (i >= count) {
    if (result.ok !== false) failures.push([current.id, "expected rejection"]);
  } else if (!result.ok || result.sha256 !== expected[i].sha256) {
    failures.push([
      current.id,
      result.error ?? result.sha256,
      result.width,
      result.height,
      expected[i].width,
      expected[i].height,
    ]);
  } else assert.deepEqual(result, expected[i], current.id);
}
if (failures.length) {
  for (const f of failures) console.error(JSON.stringify(f));
  assert.fail(failures.length + " preview comparisons failed");
}
const receipt = {
  schemaVersion: 1,
  kind: "private-image-previews",
  sourceSha256: Object.fromEntries(
    [
      "Cargo.toml",
      "Cargo.lock",
      "LICENSE.Sharp",
      "NOTICE.Sharp",
      "src/vips.rs",
      "src/vips/native.rs",
      "src/vips/raster.rs",
      "src/bin/svg-raster-parity.rs",
      "test/verify-preview.mjs",
      "src/vips/preview.rs",
      "src/vips/rendition.rs",
      "src/vips/preparation.rs",
    ].map((f) => [
      f,
      hash(readFileSync(root + "rust/adapters/media-image/" + f)),
    ]),
  ),
  originalSharp: {
    version: sharp.versions.sharp,
    sourceSha256: hash(readFileSync(require.resolve("sharp"))),
  },
  cases: count,
  rejections: cases.length - count,
  fixtureSha256: hash(JSON.stringify(cases)),
  outputSha256: hash(JSON.stringify(actual.slice(0, count))),
  librarySha256: hash(readFileSync(library)),
  versions,
};
console.log(JSON.stringify(receipt));
if (process.env.IMAGE_PREVIEW_RECEIPT)
  writeFileSync(
    process.env.IMAGE_PREVIEW_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
  );
