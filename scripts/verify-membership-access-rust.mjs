// Compare the public selector over synthetic memberships. No provider calls.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { PatreonAccessPolicy } from "../packages/integrations/dist/patreon-policy.js";

const choices = [
  [],
  ["one"],
  ["One"],
  ["two"],
  ["one", "three"],
  ["three", "one", "one"],
  ["tier:2", "benefit:1"],
  ["猫"],
  ["猫", "tier:2"],
  ["benefit:1"],
];
const rows = [];
const expected = [];
for (const active of [true, false])
  for (const safetyHold of [true, false])
    for (const selectorIds of choices)
      for (const verified of choices) {
        const mapping = { active, safetyHold, selectorIds };
        rows.push(JSON.stringify({ ...mapping, verified }));
        expected.push(PatreonAccessPolicy.evaluateAccess(mapping, verified));
      }
const result = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/packages/membership-access/Cargo.toml",
    "--example",
    "selections",
  ],
  { encoding: "utf8", input: rows.join("\n") + "\n" },
);
if (result.error) throw result.error;
assert.equal(result.status, 0, result.stderr);
const actual = result.stdout
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.deepEqual(actual, expected);
console.log(
  "Compared",
  rows.length,
  "membership selections with the integration package.",
);
