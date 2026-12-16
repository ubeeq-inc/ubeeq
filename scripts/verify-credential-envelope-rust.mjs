// Synthetic records only. No host configuration, accounts or network.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  encryptCredentialEnvelope as seal,
  decryptCredentialEnvelope as open,
  CredentialEnvelopeError,
} from "../packages/integrations/dist/credential-envelope.js";

const key = Buffer.alloc(32, 7);
const other = Buffer.alloc(32, 8);
const values = [
  "",
  "x",
  "ab",
  "abc",
  "a\0b\nc",
  "👩🏾‍🎨 漢字 ⛄ e\u0301",
  JSON.stringify({ accessToken: "example", refreshToken: "synthetic" }),
  ...[15, 16, 17, 31, 32, 33, 255, 4096].map((n) => "x".repeat(n)),
];
const valid = values.map((value) => seal(value, key));
const sample = valid[1];
const parts = sample.split(".");
const invalid = [
  "",
  "v1...",
  "v1.a.b.c",
  sample + ".extra",
  sample.replace("v1.", "v2."),
  sample + "=",
  sample + " ",
  seal("synthetic", other),
  ...[1, 2, 3].flatMap((index) => {
    const bytes = Buffer.from(parts[index], "base64url");
    bytes[0] ^= 1;
    return [bytes.toString("base64url"), "", parts[index] + "="].map(
      (replacement) => parts.with(index, replacement).join("."),
    );
  }),
];
// Nonzero pad bits decode to the original tag and body under a permissive decoder.
const alphabet =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
for (const index of [2, 3]) {
  const encoded = parts[index];
  const alias =
    encoded.slice(0, -1) + alphabet[alphabet.indexOf(encoded.at(-1)) ^ 1];
  assert.deepEqual(
    Buffer.from(alias, "base64url"),
    Buffer.from(encoded, "base64url"),
  );
  invalid.push(parts.with(index, alias).join("."));
}
for (const value of invalid)
  assert.throws(() => open(value, key), CredentialEnvelopeError);
const inputs = [...valid, ...invalid];
const run = spawnSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/integrations/credential-envelope/Cargo.toml",
    "--example",
    "interop",
  ],
  { encoding: "utf8", input: inputs.join("\n") + "\n", timeout: 120_000 },
);
if (run.error) throw run.error;
assert.equal(run.status, 0, run.stderr);
const lines = run.stdout.trimEnd().split("\n");
assert.equal(lines.length, inputs.length);
for (const [i, value] of values.entries()) {
  assert.notEqual(lines[i].split(".")[1], valid[i].split(".")[1]);
  assert.equal(open(lines[i], key), value);
  assert.throws(() => open(lines[i], other), CredentialEnvelopeError);
}
assert.deepEqual(
  lines.slice(valid.length),
  invalid.map(() => "-"),
);
console.log(
  `Verified ${valid.length} Node → Rust → Node records and ${invalid.length} mutual rejections.`,
);
