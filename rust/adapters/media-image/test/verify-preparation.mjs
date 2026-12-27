import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(
  process.env.IMAGE_PREPARATION_REFERENCE_PACKAGE ??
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

async function add(id, source, options) {
  const c = { id, bytes: [...source], ...options };
  cases.push(c);
  const metadata = await sharp(source).metadata();
  let pipeline = sharp(source)
    .rotate()
    .resize(c.width, c.height, {
      fit: c.fit,
      withoutEnlargement: c.fit === "inside",
    });
  if (c.background) {
    const [r, g, b] = c.background;
    pipeline = pipeline.flatten({ background: { r, g, b } });
  }
  const preview = c.format === "jpeg-preview";
  const png = metadata.hasAlpha && !c.background && !preview;
  pipeline = preview
    ? pipeline.jpeg({ quality: c.quality, mozjpeg: true })
    : c.format === "webp"
      ? pipeline.webp({ quality: c.quality })
      : png
        ? pipeline.png()
        : pipeline.jpeg({
            quality: c.quality,
            chromaSubsampling: c.subsample ? "4:2:0" : "4:4:4",
          });
  const { data, info } = await pipeline.toBuffer({ resolveWithObject: true });
  expected.push({
    id,
    ok: true,
    bytes: [...data],
    sha256: hash(data),
    width: info.width,
    height: info.height,
    mimeType:
      c.format === "webp" ? "image/webp" : png ? "image/png" : "image/jpeg",
  });
  return data;
}
const inside = {
  width: 91,
  height: 73,
  fit: "inside",
  quality: 97,
  subsample: false,
};
const cover = {
  width: 53,
  height: 37,
  fit: "cover",
  background: [255, 255, 255],
  quality: 78,
  subsample: true,
};
for (const [width, height, channels] of [
  [19, 13, 4],
  [187, 119, 3],
  [375, 91, 4],
  [1, 19, 3],
]) {
  const raw = { width, height, channels };
  const pixels = Buffer.alloc(width * height * channels);
  for (let i = 0; i < pixels.length; i++)
    pixels[i] = (i * 17 + Math.floor(i / (width * channels)) * 29) % 256;
  for (const format of ["png", "jpeg", "webp", "gif", "avif"]) {
    const source = await sharp(pixels, { raw })[format]().toBuffer();
    await add([width, height, format, "webp"].join("-"), source, {
      ...inside,
      format: "webp",
      quality: 85,
    });
    await add([width, height, format, "jpeg-preview"].join("-"), source, {
      ...inside,
      format: "jpeg-preview",
      quality: width === 19 ? 67 : 82,
    });
    for (const options of [inside, cover])
      await add(
        [width, height, format, options.fit].join("-"),
        source,
        options,
      );
  }
  if (width === 187)
    for (const orientation of [2, 3, 5, 6, 7, 8]) {
      const source = await sharp(pixels, { raw })
        .withMetadata({ orientation })
        .jpeg()
        .toBuffer();
      await add("orientation-webp-" + orientation, source, {
        ...inside,
        format: "webp",
        quality: 75,
      });
      for (const options of [inside, cover])
        await add(
          "orientation-" + orientation + "-" + options.fit,
          source,
          options,
        );
    }
}
const odd = await sharp({
  create: { width: 805, height: 513, channels: 3, background: "#546789" },
})
  .jpeg()
  .toBuffer();
for (const options of [inside, cover])
  await add("odd-jpeg-" + options.fit, odd, options);
// A small fixture can fit in the native sequential decoder's strip cache.
// Move a non-symmetric patch across a larger canvas in every EXIF direction.
for (const orientation of [1, 2, 3, 4, 5, 6, 7, 8]) {
  const source = await sharp({
    create: { width: 2160, height: 1363, channels: 3, background: "#5f0e36" },
  })
    .composite([
      {
        input: {
          create: {
            width: 321,
            height: 199,
            channels: 3,
            background: "#eaf976",
          },
        },
        top: 9,
        left: 71,
      },
    ])
    .withMetadata({ orientation })
    .jpeg()
    .toBuffer();
  await add("preview-" + orientation, source, {
    ...inside,
    width: 320,
    height: 320,
    format: "jpeg-preview",
    quality: 82,
  });
  await add("large-oriented-jpeg-" + orientation, source, {
    ...inside,
    width: 1920,
    height: 1920,
    format: "webp",
    quality: 85,
  });
}

const wide = await sharp({
  create: { width: 2561, height: 997, channels: 4, background: "#2468ac80" },
})
  .png()
  .toBuffer();
const display = await add("large-webp", wide, {
  ...inside,
  width: 2048,
  height: 2048,
  format: "webp",
  quality: 85,
});
await add("derived-webp", display, {
  ...inside,
  width: 320,
  height: 320,
  format: "webp",
  quality: 75,
});
const narrow = cases.find((c) => c.id === "1-19-png-cover");
const turned = cases.find((c) => c.id === "large-oriented-jpeg-6");
const preview = cases.find((c) => c.id === "preview-1");
const count = cases.length;
for (const failure of [
  { maxSourceBytes: 1 },
  { maxInputPixels: 1 },
  { maxOutputPixels: 1 },
  { maxOutputBytes: 1 },
  { width: 0 },
  { height: 0 },
  { quality: 101 },
  { quality: 0 },
  { bytes: [1, 2, 3] },
])
  cases.push({
    ...preview,
    ...failure,
    id: "preview-rejection-" + cases.length,
  });
cases.push(
  { ...turned, id: "rotated-input-limit", maxInputPixels: 2160 * 1363 - 1 },
  { ...turned, id: "rotated-output-limit", maxOutputPixels: 1920 },
);
for (const change of [
  { quality: 0 },
  { quality: 101 },
  { maxOutputBytes: 1 },
  { maxInputPixels: 1 },
])
  cases.push({ ...cases[0], ...change, id: "webp-rejection-" + cases.length });
cases.push({
  ...narrow,
  id: "oversized-intermediate",
  maxOutputPixels: cover.width * cover.height,
});
for (const limits of [
  { maxSourceBytes: 1 },
  { maxInputPixels: 1 },
  { maxOutputPixels: 1 },
  { maxOutputBytes: 1 },
  { width: 0 },
  { quality: 101 },
  { bytes: [1, 2, 3] },
  {
    bytes: [
      ...Buffer.from(
        '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="30"/>',
      ),
    ],
  },
])
  cases.push({ ...cases[0], ...limits, id: "rejection-" + cases.length });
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
for (const [i, c] of cases.entries()) {
  const row = actual[i];
  assert.equal(row.id, c.id);
  if (i >= count) {
    assert.equal(row.ok, false, c.id);
    continue;
  }
  if (!row.ok || row.sha256 !== expected[i].sha256) {
    failures.push([
      c.id,
      row.error ?? row.sha256,
      row.width,
      row.height,
      expected[i].width,
      expected[i].height,
    ]);
  } else assert.deepEqual(row, expected[i], c.id);
}
assert.deepEqual(failures, []);
const receipt = {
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
      "test/verify-preparation.mjs",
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
if (process.env.IMAGE_PREPARATION_RECEIPT)
  writeFileSync(
    process.env.IMAGE_PREPARATION_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
  );
