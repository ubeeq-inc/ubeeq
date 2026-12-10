import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, writeFile, rm } from "node:fs/promises";
import { join, isAbsolute } from "node:path";
import { tmpdir } from "node:os";
const ffmpeg = process.env.TEST_FFMPEG_PATH,
  ffprobe = process.env.TEST_FFPROBE_PATH;
assert.ok(
  ffmpeg && ffprobe && isAbsolute(ffmpeg) && isAbsolute(ffprobe),
  "Explicit local native tools are required; no downloaded tools or skipped qualification.",
);
const directory = await mkdtemp(join(tmpdir(), "sequence-native-contract-"));
const execute = (args) =>
  execFileSync(ffmpeg, ["-nostdin", "-v", "error", ...args], {
    timeout: 30_000,
    maxBuffer: 4 * 1024 * 1024,
  });
const limits = {
  minWidth: 2,
  maxWidth: 256,
  minHeight: 2,
  maxHeight: 256,
  maxClips: 4,
  maxDurationSeconds: 5,
  frameRates: [
    [30, 1],
    [30000, 1001],
  ],
  minGainDb: -80,
  maxGainDb: 12,
};
const composition = {
  output: {
    width: 64,
    height: 64,
    fps: { num: 30, den: 1 },
    audioSampleRate: 48000,
    audioChannels: 2,
    colorMode: "sdr-rec709",
    background: "black",
  },
  clips: [{ inFrame: 0, outFrame: 30, audio: { muted: false } }],
};
const cases = [];
try {
  const sources = {};
  for (const hasAudio of [false, true]) {
    const path = join(directory, "video-" + hasAudio + ".mp4");
    execute([
      "-f",
      "lavfi",
      "-i",
      "testsrc2=size=128x96:rate=30:duration=2",
      ...(hasAudio
        ? ["-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:a", "aac"]
        : ["-an"]),
      "-c:v",
      "libx264",
      "-pix_fmt",
      "yuv420p",
      "-n",
      path,
    ]);
    sources[String(hasAudio)] = {
      bytes: [...(await readFile(path))],
      mimeType: "video/mp4",
    };
  }
  for (const format of ["png", "jpg"]) {
    const path = join(directory, "still." + format);
    execute([
      "-f",
      "lavfi",
      "-i",
      "color=c=red:size=96x64",
      "-frames:v",
      "1",
      "-n",
      path,
    ]);
    sources[format] = {
      bytes: [...(await readFile(path))],
      mimeType: format === "png" ? "image/png" : "image/jpeg",
    };
  }
  for (const [id, source] of Object.entries(sources))
    cases.push({
      id,
      operation: "render",
      composition,
      sources: [source],
      maxOutputBytes: 1024 * 1024,
    });
  const mixed = structuredClone(composition);
  mixed.clips = [
    { inFrame: 3, outFrame: 18, audio: { muted: false, gainDb: -3 } },
    { inFrame: 0, outFrame: 15, audio: { muted: true } },
  ];
  cases.push({
    id: "mixed",
    operation: "render",
    composition: mixed,
    sources: [sources.true, sources.png],
    maxOutputBytes: 1024 * 1024,
  });
  const ntsc = structuredClone(composition);
  ntsc.output.fps = { num: 30000, den: 1001 };
  cases.push({
    id: "ntsc",
    operation: "render",
    composition: ntsc,
    sources: [sources.true],
    maxOutputBytes: 1024 * 1024,
  });
  cases.push(
    {
      id: "output-budget",
      operation: "render",
      composition,
      sources: [sources.true],
      maxOutputBytes: 1,
      expectedOk: false,
    },
    {
      id: "malformed",
      operation: "render",
      composition,
      sources: [{ bytes: [1, 2, 3], mimeType: "video/mp4" }],
      maxOutputBytes: 1024 * 1024,
      expectedOk: false,
    },
  );
  const results = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "run",
        "--quiet",
        "--locked",
        "--offline",
        "--manifest-path",
        "rust/adapters/media-ffmpeg/Cargo.toml",
        "--bin",
        "sequence-parity",
      ],
      {
        input: JSON.stringify({
          native: true,
          ffmpeg,
          ffprobe,
          timeoutMs: 30_000,
          limits,
          cases,
        }),
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        timeout: 600_000,
      },
    ),
  );
  assert.equal(results.length, cases.length);
  for (let i = 0; i < results.length; i++) {
    const c = cases[i],
      r = results[i];
    assert.equal(
      r.ok,
      c.expectedOk ?? true,
      "Native sequence: " + c.id + " " + (r.diagnostic ?? ""),
    );
    if (r.ok) {
      assert.equal(r.result.width, 64);
      assert.equal(r.result.height, 64);
      assert.equal(r.result.mimeType, "video/mp4");
      assert.ok(
        Math.abs(r.result.durationSeconds - (c.id === "ntsc" ? 1.001 : 1)) <
          0.12,
      );
      assert.ok(
        r.result.bytes.length > 0 && r.result.bytes.length <= c.maxOutputBytes,
      );
      const path = join(directory, "verified-" + i + ".mp4");
      await writeFile(path, Uint8Array.from(r.result.bytes));
      execute(["-xerror", "-i", path, "-f", "null", "-"]);
      const probe = JSON.parse(
        execFileSync(
          ffprobe,
          ["-v", "error", "-show_streams", "-show_format", "-of", "json", path],
          { encoding: "utf8", timeout: 10_000 },
        ),
      );
      assert.ok(
        probe.streams.some(
          (s) => s.codec_type === "video" && s.width === 64 && s.height === 64,
        ),
      );
      assert.ok(
        probe.streams.some(
          (s) =>
            s.codec_type === "audio" &&
            s.sample_rate === "48000" &&
            s.channels === 2,
        ),
      );
    }
  }
  console.log(
    `${cases.length} native Rust sequence contracts passed with complete independent MP4 decoding and output stream verification.`,
  );
} finally {
  await rm(directory, { recursive: true, force: true });
}
