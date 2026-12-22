// Compare the two public URL builders on synthetic inputs without networking.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  bunnyCdnUrl,
  bunnyStoragePath,
  bunnyStreamUrl,
} from "../packages/integrations/dist/bunny.js";

const library = "170";
const video = "01234567-89ab-cdef-0123-456789ABcdef";
const cases = [];
for (const mode of ["embed", "play"]) {
  for (const id of [
    library,
    "1",
    "123456789012",
    "",
    "0",
    "01",
    "1e4",
    "१२",
    " 123",
    "1234567890123",
    "3\n",
  ]) {
    cases.push([mode, id, video]);
  }
  for (const id of [
    video.toLowerCase(),
    video.toUpperCase(),
    "",
    video + "/",
    video.slice(1),
    video.replace("-", "."),
    video.replace("A", "z"),
  ]) {
    cases.push([mode, library, id]);
  }
}
for (const value of [
  "",
  ".",
  "..",
  "/album",
  "album/",
  "album//",
  "a//b",
  "a/./b",
  "a/../b",
  "作品/Été +.mp4",
  "a!~*'()",
  "1.0",
  "\\",
  "%2f",
  "a?key",
  "#tag",
  "a\u0000b",
  "a\u007fb",
  "a".repeat(1024),
  "a".repeat(1025),
  "😀".repeat(512),
  "😀".repeat(513),
]) {
  cases.push(
    ["storage", value, false],
    ["storage", value, true],
    ["cdn", "album-1.b-cdn.net", value],
  );
}
for (const host of [
  "x.b-cdn.net",
  "9.b-cdn.net",
  "a-.b-cdn.net",
  "a.b-cdn.net.example",
  "a.example",
  "A.b-cdn.net",
  "-a.b-cdn.net",
  "a.b-cdn.net:443",
  "x@y.b-cdn.net",
  ".b-cdn.net",
]) {
  cases.push(["cdn", host, "album/a b.jpg"]);
}
function reference([kind, a, b]) {
  try {
    return {
      value:
        kind === "storage"
          ? bunnyStoragePath(a, b)
          : kind === "cdn"
            ? bunnyCdnUrl(a, b)
            : bunnyStreamUrl(a, b, { embed: kind === "embed" }),
    };
  } catch (err) {
    return { error: err.message };
  }
}
const run = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/integrations/bunny/Cargo.toml",
    "--example",
    "links",
  ],
  {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
    encoding: "utf8",
    input: JSON.stringify(cases),
  },
);
if (run.error) throw run.error;
assert.equal(run.status, 0, run.stderr);
const output = JSON.parse(run.stdout);
assert.equal(output.length, cases.length);
const expected = cases.map(reference);
for (const [i, value] of output.entries())
  assert.deepEqual(value, expected[i], "Bunny link case " + i);
console.log(
  "Compared",
  cases.length,
  "Bunny public links and paths including",
  expected.filter((row) => row.error).length,
  "rejections.",
);
