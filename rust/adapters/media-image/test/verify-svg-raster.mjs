import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(
  process.env.SVG_RASTER_REFERENCE_PACKAGE ??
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
const images = [
  '<svg xmlns="http://www.w3.org/2000/svg" width="127" height="79"><rect width="127" height="79" fill="#d2309f"/><path d="M1 1L61 9Q125 79 3 67Z" fill="#1597aa"/></svg>',
  '<svg xmlns="http://www.w3.org/2000/svg" width="127" height="79"><path d="M1 1L61 9Q125 79 3 67Z" fill="#1597aa" opacity=".47"/></svg>',
  '<svg xmlns="http://www.w3.org/2000/svg" width="127" height="79"><defs><radialGradient id="r"><stop stop-color="#123456"/><stop offset="1" stop-color="#9988ee"/></radialGradient></defs><rect width="127" height="79" fill="url(#r)"/><circle cx="32.25" cy="32.125" r="20.4" fill="rgba(255,0,9,.37)"/></svg>',
];
const png = await sharp({
  create: {
    width: 23,
    height: 17,
    channels: 4,
    background: { r: 123, g: 44, b: 218, alpha: 0.4 },
  },
})
  .png()
  .toBuffer();
images.push(
  `<svg xmlns="http://www.w3.org/2000/svg" width="127" height="79"><defs><clipPath id="c"><circle cx="52" cy="39" r="31"/></clipPath></defs><image href="data:image/png;base64,${png.toString("base64")}" x="-4.25" y="2.125" width="143.5" height="91.25" preserveAspectRatio="none" clip-path="url(#c)"/></svg>`,
);
for (const [i, svg] of images.entries())
  for (const density of [72, 144])
    for (const [width, height] of [
      [127, 79],
      [254, 158],
      [81, 53],
      [43, 43],
    ])
      for (const format of ["png", "jpeg", "webp"]) {
        const id = `svg-${i}-${density}-${width}-${height}-${format}`;
        const c = { id, svg, density, width, height, format, quality: 90 };
        cases.push(c);
        try {
          let image = sharp(Buffer.from(svg), {
            unlimited: true,
            limitInputPixels: 40_000_000,
            density,
          }).resize(width, height);
          image =
            format === "png"
              ? image.png()
              : format === "jpeg"
                ? image.jpeg({ quality: 90 })
                : image.webp({ quality: 90 });
          const b = await image.toBuffer();
          const metadata = await sharp(b).metadata();
          assert.equal(metadata.width, width);
          assert.equal(metadata.height, height);
          expected.push({
            id,
            ok: true,
            bytes: [...b],
            sha256: hash(b),
            width,
            height,
            mimeType: "image/" + format,
          });
        } catch (e) {
          expected.push({ id, ok: false, error: e.message });
        }
      }
for (const [i, svg] of images.entries()) {
  for (const compressionLevel of [0, 1, 6, 9]) {
    const id = "png-" + i + "-" + compressionLevel;
    const width = 127,
      height = 79;
    cases.push({ id, svg, width, height, format: "png", compressionLevel });
    const bytes = await sharp(Buffer.from(svg))
      .png({ compressionLevel })
      .toBuffer();
    expected.push({
      id,
      ok: true,
      bytes: [...bytes],
      sha256: hash(bytes),
      width,
      height,
      mimeType: "image/png",
    });
  }
}
for (const [format, compressionLevel] of [
  ["png", 10],
  ["jpeg", 9],
  ["webp", 0],
]) {
  const id = "invalid-" + format;
  cases.push({
    id,
    svg: images[0],
    width: 127,
    height: 79,
    format,
    compressionLevel,
  });
  expected.push({
    id,
    ok: false,
    error: "Expected PNG format and compression level 0 through 9",
  });
}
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
const failures = [];
for (let i = 0; i < cases.length; i++) {
  try {
    assert.deepEqual(actual[i], expected[i]);
  } catch {
    failures.push({
      id: cases[i].id,
      node: expected[i].ok
        ? { sha256: expected[i].sha256, length: expected[i].bytes.length }
        : expected[i],
      rust: actual[i].ok
        ? { sha256: actual[i].sha256, length: actual[i].bytes.length }
        : actual[i],
    });
  }
}
const probes = [
  { id: "source-budget", maxSourceBytes: 1 },
  { id: "input-pixel-budget", maxInputPixels: 1 },
  { id: "output-pixel-budget", maxOutputPixels: 1 },
  { id: "encoded-byte-budget", maxOutputBytes: 1 },
  { id: "invalid-dimensions", width: 0 },
].map((p) => ({ ...cases[0], ...p }));
const rejected = JSON.parse(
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
        cases: probes,
      }),
      maxBuffer: 8 * 1024 * 1024,
      timeout: 600000,
    },
  ),
);
assert.equal(rejected.length, probes.length);
assert.ok(
  rejected.every((r) => r.ok === false && !r.bytes),
  "Rust execution probes must reject without partial output.",
);
const result = {
  status: failures.length ? "fail" : "pass",
  cases: cases.length,
  rustBudgetProbes: probes.length,
  passed: cases.length - failures.length,
  failures,
  fixtureSha256: hash(JSON.stringify(cases)),
  native: {
    vips: versions.vips,
    rsvg: versions.rsvg,
    sha256: hash(readFileSync(library)),
  },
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
      "test/verify-svg-raster.mjs",
    ].map((f) => [
      f,
      hash(readFileSync(root + "rust/adapters/media-image/" + f)),
    ]),
  ),
  originalSharp: {
    version: sharp.versions.sharp,
    sourceSha256: hash(readFileSync(require.resolve("sharp"))),
  },
  scope:
    "Actual Sharp and native raster output bytes plus independent Rust decode. No product layout or configured worker qualification.",
};
if (process.env.SVG_RASTER_RECEIPT)
  writeFileSync(
    process.env.SVG_RASTER_RECEIPT,
    JSON.stringify(result, null, 2) + "\n",
  );
console.log(
  JSON.stringify(
    { ...result, sourceSha256: undefined, failures: failures.slice(0, 15) },
    null,
    2,
  ),
);
assert.equal(
  failures.length,
  0,
  "Complete raster bytes must match the actual original Sharp operation.",
);
