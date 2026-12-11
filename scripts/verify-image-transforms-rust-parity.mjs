import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { writeFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  referenceTransform,
  createTextWatermarkOverlaySvg,
} from "../rust/adapters/media-image/tests/reference-transforms.mjs";
const require = createRequire(import.meta.url);
const sharp = require("sharp");
const library = require.resolve(
  `@img/sharp-libvips-${process.platform}-${process.arch}/binary`,
);
const versions = require(
  `@img/sharp-libvips-${process.platform}-${process.arch}/versions`,
);
const hash = (b) => createHash("sha256").update(b).digest("hex");
const cases = [];
const source = await sharp({
  create: { width: 127, height: 79, channels: 3, background: "#4f7ca3" },
})
  .png()
  .toBuffer();
const alpha = await sharp({
  create: {
    width: 91,
    height: 63,
    channels: 4,
    background: { r: 53, g: 90, b: 180, alpha: 0.7 },
  },
})
  .png()
  .toBuffer();
const watermark = await sharp({
  create: {
    width: 19,
    height: 13,
    channels: 4,
    background: { r: 210, g: 40, b: 80, alpha: 0.45 },
  },
})
  .png()
  .toBuffer();
const add = (id, change = {}) =>
  cases.push({ id, sourceBytes: [...source], ...change });
add("opaque-original");
add("alpha-original", { sourceBytes: [...alpha] });
for (const b of [-50, -7.5, 0, 12.3, 50])
  for (const c of [-50, 0, 23.4, 100])
    add(`adjust-${b}-${c}`, { adjustments: { brightness: b, contrast: c } });
for (const position of [
  "bottom-right",
  "bottom-left",
  "top-right",
  "top-left",
  "center",
  "tiled",
]) {
  for (const opacity of [0, 0.3, 1]) {
    add("graphic-" + position + "-" + opacity, {
      graphicWatermark: { assetId: "watermark", position, opacity },
      watermarkBytes: [...watermark],
    });
  }
  add("text-" + position, {
    textWatermark: { text: 'Owned & <shared> "demo"', position },
  });
  add("combined-" + position, {
    adjustments: { brightness: 12, contrast: 15 },
    graphicWatermark: { assetId: "watermark", position },
    watermarkBytes: [...watermark],
    textWatermark: { text: "Hello", position, opacity: 0.4 },
  });
  cases.push({
    id: "svg-" + position,
    mode: "svg",
    width: 127,
    height: 79,
    textWatermark: { text: 'Owned & <shared> "demo"', position },
  });
}
add("auto-solid", { adjustments: { autoLuminance: true } });
const gradient = Buffer.from(
  Array.from({ length: 256 * 128 * 3 }, (_, i) => Math.floor(i / 3) % 256),
);
const gradientPng = await sharp(gradient, {
  raw: { width: 256, height: 128, channels: 3 },
})
  .png()
  .toBuffer();
add("auto-gradient", {
  sourceBytes: [...gradientPng],
  adjustments: { autoLuminance: true },
});
add("auto-gradient-explicit", {
  sourceBytes: [...gradientPng],
  adjustments: { autoLuminance: true, brightness: 2.3, contrast: -1.4 },
});

const formats = [];
const large = Buffer.from(
  Array.from({ length: 1179 * 763 * 4 }, (_, i) =>
    i % 4 === 3
      ? Math.floor(i / 4) % 251
      : (Math.floor(i / 4) * 13 + (i % 4) * 57) % 256,
  ),
);
const build = sharp(large, { raw: { width: 1179, height: 763, channels: 4 } });
for (const format of ["png", "jpeg", "webp", "tiff", "gif", "avif"]) {
  const bytes = await build.clone()[format]().toBuffer();
  formats.push([format, bytes]);
  add("original-" + format, { sourceBytes: [...bytes] });
  add("adjusted-" + format, {
    sourceBytes: [...bytes],
    adjustments: { brightness: -13.7, contrast: 73 },
  });
  add("automatic-" + format, {
    sourceBytes: [...bytes],
    adjustments: { autoLuminance: true },
  });
}
for (const space of ["b-w", "rgb16", "cmyk"]) {
  const bytes = await sharp(source)
    .toColourspace(space)
    [space === "cmyk" ? "jpeg" : "png"]()
    .toBuffer();
  add("space-" + space, { sourceBytes: [...bytes] });
  add("space-adjust-" + space, {
    sourceBytes: [...bytes],
    adjustments: { brightness: 13.7, contrast: -23.4 },
  });
}
const greyAlpha = await sharp(alpha).greyscale().ensureAlpha().png().toBuffer();
add("grey-alpha", { sourceBytes: [...greyAlpha] });
add("grey-alpha-adjust", {
  sourceBytes: [...greyAlpha],
  adjustments: { brightness: 3, contrast: 30 },
});
const profileP3 = await sharp(source).withIccProfile("p3").png().toBuffer();
add("p3-profile", { sourceBytes: [...profileP3] });
add("p3-profile-adjust", {
  sourceBytes: [...profileP3],
  adjustments: { brightness: 2.3, contrast: 19.4 },
});
for (let orientation = 1; orientation <= 8; orientation++) {
  const bytes = await sharp(gradientPng)
    .withMetadata({ orientation })
    .jpeg()
    .toBuffer();
  add("oriented-" + orientation, { sourceBytes: [...bytes] });
  add("oriented-auto-" + orientation, {
    sourceBytes: [...bytes],
    adjustments: { autoLuminance: true },
  });
}
const sourceSvg = Buffer.from(
  '<svg xmlns="http://www.w3.org/2000/svg" width="127" height="79"><rect x="3" y="2" width="81" height="51" fill="#76a" fill-opacity="0.73"/></svg>',
);
add("svg-source", { sourceBytes: [...sourceSvg] });
add("svg-adjust-source", {
  sourceBytes: [...sourceSvg],
  adjustments: { brightness: 12, contrast: 30 },
});
for (const scale of [0, 0.03, 0.5, 1])
  for (const marginPercent of [0, 0.02, 0.25])
    for (const position of ["center", "bottom-right", "tiled"]) {
      add("graphic-geometry-" + scale + "-" + marginPercent + "-" + position, {
        sourceBytes: [...alpha],
        graphicWatermark: {
          assetId: "watermark",
          position,
          scale,
          marginPercent,
          opacity: 0.41,
        },
        watermarkBytes: [...gradientPng],
      });
    }
for (const opacity of [0, 0.000001, 0.3, 0.9999999, 1])
  for (const position of ["center", "tiled"]) {
    add("unicode-combined-" + opacity + "-" + position, {
      sourceBytes: [...alpha],
      textWatermark: { text: "Æ ß ü 你好 🌿", opacity, position },
      graphicWatermark: { assetId: "watermark", position, opacity },
      watermarkBytes: [...watermark],
    });
    cases.push({
      id: "unicode-svg-" + opacity + "-" + position,
      mode: "svg",
      width: 125,
      height: 83,
      textWatermark: { text: "Æ ß ü 你好 🌿", opacity, position },
    });
  }

for (const width of [1601, 2800]) {
  const raw = Buffer.from(
    Array.from(
      { length: width * 113 * 3 },
      (_, i) => (i * 13 + Math.floor(i / 3)) % 256,
    ),
  );
  const bytes = await sharp(raw, { raw: { width, height: 113, channels: 3 } })
    .jpeg({ quality: 92 })
    .toBuffer();
  add("auto-jpeg-preload-" + width, {
    sourceBytes: [...bytes],
    adjustments: { autoLuminance: true },
  });
}
for (const format of ["jpeg", "webp"]) {
  const bytes = await sharp(gradientPng)[format]().toBuffer();
  add("graphic-decoder-" + format, {
    sourceBytes: [...alpha],
    graphicWatermark: {
      assetId: "watermark",
      position: "tiled",
      opacity: 0.41,
    },
    watermarkBytes: [...bytes],
  });
}
const orientedGraphic = await sharp(gradientPng)
  .withMetadata({ orientation: 6 })
  .jpeg()
  .toBuffer();
add("graphic-retains-decoded-orientation", {
  graphicWatermark: { assetId: "watermark", position: "center" },
  watermarkBytes: [...orientedGraphic],
});
const expected = [];
for (const c of cases) {
  try {
    if (c.mode === "svg") {
      expected.push({
        ok: true,
        svg: createTextWatermarkOverlaySvg(
          c.width,
          c.height,
          c.textWatermark,
        ).toString(),
      });
      continue;
    }
    const result = await referenceTransform({
      ...c,
      sourceBytes: Uint8Array.from(c.sourceBytes),
      watermarkBytes: c.watermarkBytes
        ? Uint8Array.from(c.watermarkBytes)
        : undefined,
    });
    expected.push({
      ok: true,
      bytes: Buffer.from(result.bytes),
      mimeType: result.mimeType,
    });
  } catch (e) {
    expected.push({ ok: false, error: e.message });
  }
}
const outputDirectory = mkdtempSync(join(tmpdir(), "ubeeq-image-transform-"));
const probes = [
  {
    id: "oversized-source-svg",
    sourceBytes: [
      ...Buffer.from(
        '<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="1"/>',
      ),
    ],
    pattern: "SVG image exceeds dimension limits",
  },

  {
    id: "empty-source",
    sourceBytes: [],
    pattern: "source exceeds byte budget",
  },
  {
    id: "source-budget",
    sourceBytes: [...source],
    maxSourceBytes: 1,
    pattern: "source exceeds byte budget",
  },
  {
    id: "pixel-budget",
    sourceBytes: [...source],
    maxPixels: 1,
    pattern: "exceeds pixel limit",
  },
  {
    id: "output-budget",
    sourceBytes: [...source],
    maxOutputBytes: 1,
    pattern: "exceeds byte budget",
  },
  {
    id: "invalid-pixel-budget",
    sourceBytes: [...source],
    maxPixels: 0,
    pattern: "Invalid image transform budgets",
  },
  {
    id: "invalid-output-budget",
    sourceBytes: [...source],
    maxOutputBytes: 0,
    pattern: "Invalid image transform budgets",
  },
  {
    id: "missing-graphic-bytes",
    sourceBytes: [...source],
    graphicWatermark: { position: "center" },
    watermarkBytes: [],
    pattern: "source exceeds byte budget",
  },
];
const input = {
  outputDirectory,
  library,
  vipsVersion: versions.vips,
  rsvgVersion: versions.rsvg.split(".").map(Number),
  sha256: hash(require("node:fs").readFileSync(library)),
  cases: [...cases, ...probes],
};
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
      "image-transform-parity",
    ],
    {
      input: JSON.stringify(input),
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      timeout: 600000,
    },
  ),
);
assert.equal(actual.length, cases.length + probes.length);
for (const [i, p] of probes.entries()) {
  assert.equal(actual[cases.length + i].ok, false, p.id);
  assert.ok(
    actual[cases.length + i].error.includes(p.pattern),
    p.id + ": " + actual[cases.length + i].error,
  );
}
const failures = [];
for (const [i, c] of cases.entries()) {
  try {
    if (expected[i].bytes && actual[i].ok) {
      assert.equal(actual[i].path, join(outputDirectory, `${i}.png`));
      actual[i] = {
        ok: actual[i].ok,
        mimeType: actual[i].mimeType,
        bytes: readFileSync(actual[i].path),
      };
      assert.equal(Buffer.compare(actual[i].bytes, expected[i].bytes), 0, c.id);
      assert.equal(actual[i].mimeType, expected[i].mimeType);
    } else assert.deepEqual(actual[i], expected[i]);
  } catch (e) {
    const detail = {
      id: c.id,
      node: expected[i].ok
        ? {
            ...expected[i],
            bytes: expected[i].bytes?.length,
            sha256: expected[i].bytes
              ? hash(Buffer.from(expected[i].bytes))
              : null,
          }
        : expected[i],
      rust: actual[i].ok
        ? {
            ...actual[i],
            bytes: actual[i].bytes?.length,
            sha256: actual[i].bytes ? hash(Buffer.from(actual[i].bytes)) : null,
          }
        : actual[i],
    };
    if (expected[i].bytes && actual[i].bytes) {
      const a = await sharp(Buffer.from(expected[i].bytes))
        .raw()
        .toBuffer({ resolveWithObject: true });
      const b = await sharp(Buffer.from(actual[i].bytes))
        .raw()
        .toBuffer({ resolveWithObject: true });
      detail.nodePixels = a.info;
      detail.rustPixels = b.info;
      let differences = 0;
      for (let j = 0; j < a.data.length; j++)
        if (a.data[j] !== b.data[j]) differences++;
      detail.differentPixels =
        a.data.length === b.data.length ? differences : "different lengths";
    }
    failures.push(detail);
  }
}
const sha256 = Object.fromEntries(
  [
    "rust/adapters/media-image/Cargo.toml",
    "rust/adapters/media-image/Cargo.lock",
    "rust/adapters/media-image/src/vips.rs",
    "rust/adapters/media-image/src/vips/native.rs",
    "rust/adapters/media-image/src/vips/transforms.rs",
    "rust/adapters/media-image/src/bin/image-transform-parity.rs",
    "rust/adapters/media-image/tests/reference-transforms.mjs",
    "scripts/verify-image-transforms-rust-parity.mjs",
    "package-lock.json",
  ].map((p) => [p, hash(readFileSync(p))]),
);
const receipt = {
  schemaVersion: 1,
  cases: cases.length,
  passed: cases.length - failures.length,
  failures,
  fixtureSha256: hash(JSON.stringify({ cases, probes })),
  rustBudgetProbes: probes.map((p) => p.id),
  sourceSha256: sha256,
  nativeBuild: {
    platform: process.platform,
    architecture: process.arch,
    vips: versions.vips,
    rsvg: versions.rsvg,
    sha256: input.sha256,
  },
};
if (process.env.UBEEQ_IMAGE_TRANSFORM_PARITY_RECEIPT)
  writeFileSync(
    process.env.UBEEQ_IMAGE_TRANSFORM_PARITY_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
  );
console.log(
  JSON.stringify(
    {
      cases: receipt.cases,
      passed: receipt.passed,
      fixtureSha256: receipt.fixtureSha256,
      failures,
    },
    null,
    2,
  ),
);
rmSync(outputDirectory, { recursive: true, force: true });
if (failures.length) process.exitCode = 1;
