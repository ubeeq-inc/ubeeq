// Compare complete inspection results without retaining any input media.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { inspectContentCredentials } from "../packages/processing/dist/index.js";

const limit = 2 * 1024 * 1024;
const cases = [];
function add(text, offset = 0) {
  cases.push({
    id: cases.length,
    at: "2026-01-02T03:04:05.678Z",
    bytes: [...Buffer.from(text, "latin1")],
    offset,
  });
}
for (const text of [
  "",
  "C2Pa",
  "C2PA.created",
  "C2PA.edited",
  "JUMBF",
  "Content Credentials",
  "c2pai-edit",
  "AI-generated",
  "AI-assistance",
  "midjourney",
  "generative fill before JUMBF",
  "C2PA AI-EDIT ai-generated",
  "JUMBF AI__generated",
  "C2PA AI--assisted",
  "c2pa ai assist",
  "C2PA\x00dall\xb7",
  "c2pa dall\xc2\xb7",
  "DallE jumbf",
  "content credentials STABLE DIFFUSION",
  "midjourney C2PA",
  "jumbf TrainedAlgorithmicMedia",
  "C2PA generative fill",
  "\xffc2pa\x00ai-edit",
])
  add(text);
for (const marker of ["c2pa", "jumbf", "content credentials"]) {
  for (const sep of ["", " ", "_", "-"]) {
    for (const action of [
      "generated",
      "created",
      "assisted",
      "assistance",
      "edit",
    ]) {
      add("ai" + sep + action + "\x00" + marker);
      add(marker.toUpperCase() + "\xffAI" + sep + action.toUpperCase());
    }
    add(marker + ":Generative" + sep + "AI");
  }
}
for (const text of [
  "C2PA",
  "JUMBF AI-assisted",
  "Content Credentials DALL\xb7",
]) {
  add(text, limit - text.length);
  add(text, limit - text.length + 1);
  add(text, limit);
}
const actual = JSON.parse(
  execFileSync(
    "cargo",
    [
      "+1.100.0",
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/content-credentials/Cargo.toml",
      "--example",
      "inspection",
    ],
    { input: JSON.stringify(cases), encoding: "utf8" },
  ),
);
assert.equal(actual.length, cases.length);
for (const [i, { id, at, bytes, offset }] of cases.entries()) {
  const input = Buffer.alloc(offset + bytes.length);
  input.set(bytes, offset);
  const result = inspectContentCredentials(input, at);
  assert.equal(result.verification, "not_performed");
  assert.deepEqual(actual[i], { id, result }, "inspection " + id);
}
console.log(
  cases.length +
    " complete marker inspection results match the processing package.",
);
