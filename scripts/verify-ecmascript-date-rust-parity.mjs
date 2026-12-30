import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve, join } from "node:path";
import { createHash } from "node:crypto";
import { dateParseLibrary } from "./date-parse-library.mjs";

const root = resolve(import.meta.dirname, ".."),
  manifest = resolve(
    process.env.DATE_PARSE_RUST_MANIFEST ??
      join(root, "rust/packages/ecmascript-date/Cargo.toml"),
  );
assert.equal(
  process.versions.node,
  "22.23.5",
  "Compare the exact retained Node implementation.",
);
const cases = [{ id: "undefined" }],
  add = (value, id = "case-" + cases.length) => cases.push({ id, value });
for (const value of [
  null,
  true,
  false,
  0,
  -0,
  1,
  -1,
  7,
  49,
  50,
  99,
  100,
  2026,
  1.2,
  1e21,
  1e-7,
  {},
  [],
  [null],
  ["2026", 1, 1],
  [["2026", 1], 1],
  { toString: null },
  { toString: "date" },
  [{ toString: 7 }],
  { valueOf: null },
])
  add(value);
for (let n = 0; n < 105; n++) add(n);
for (const text of [
  "",
  " ",
  "junk",
  "Jan 1",
  "January 1, 2026",
  "Dec 31 99",
  "Thu, 01 Jan 1970 00:00:00 GMT",
  "01/02/03",
  "31/01/2026",
  "2026 1 2",
  "2026.1.2",
  "2026,1,2",
  "2026-1-2",
  "2026-01-01T00:00:00.000001234567890Z",
  "2026-01-01T00:00:00.000123456789Z",
  "+275760-09-13T00:00:00.000Z",
  "+275760-09-13T00:00:00.001Z",
  "-271821-04-20T00:00:00.000Z",
  "-271821-04-19T23:59:59.999Z",
  "2026-01-01\0ignored",
  "2026-01-01 garbage",
  "(nested (comment)) Jan 1 2026",
  "Jan 1 2026 (unterminated",
  "2026-03-08T02:30:00",
  "2026-11-01T01:30:00",
  "2011-12-30T12:00:00",
  "2026-04-05T01:45:00",
  "2026-10-04T02:15:00",
])
  add(text);
for (const year of [
  "0000",
  "0001",
  "0099",
  "1969",
  "1970",
  "2000",
  "2026",
  "275760",
  "+275760",
  "-271821",
  "+999999",
  "-000000",
  "+000000",
])
  for (const month of ["01", "02", "04", "09", "12", "00", "13", "1"])
    for (const day of ["01", "20", "28", "29", "30", "31", "32", "00", "1"])
      for (const end of [
        "",
        "T00:00:00.000Z",
        "T24:00Z",
        "T24:01Z",
        "T23:59:59.999-0600",
      ])
        add(`${year}-${month}-${day}${end}`);
for (const date of [
  "2026-01-01",
  "2026-02-31",
  "+275760-09-13",
  "-271821-04-20",
])
  for (const hour of ["00", "12", "23", "24", "25", "1"])
    for (const minute of ["00", "01", "59", "60", "1"])
      for (const zone of [
        "Z",
        "z",
        "+0000",
        "-06:00",
        "+23:59",
        "+24:00",
        "+2359",
        "+2460",
        "",
        " UTC",
      ])
        add(`${date}T${hour}:${minute}${zone}`);
for (const name of [
  "Jan",
  "January",
  "JanuaryExtra",
  "jan[]",
  "Feb",
  "Dec",
  "GMT",
  "UTC",
  "EST",
  "PST",
  "AM",
  "PM",
  "junk",
  "T",
])
  for (const number of [
    "1",
    "01",
    "31",
    "49",
    "99",
    "2026",
    "0000000001",
    "12345678900000000",
  ])
    for (const separator of [" ", "-", ",", "/", ""])
      add(name + separator + number);
for (const fraction of [
  "0",
  "00",
  "000",
  "1",
  "01",
  "001",
  "0001",
  "1234",
  "000000001",
  "000001234567890",
  "00000000000000000000000000000000000000000000000001",
])
  for (const prefix of [
    "2026-01-01T00:00:00.",
    "Jan 1 2026 00:00:00.",
    "Jan 1 2026 00:00.",
  ])
    add(prefix + fraction + "Z");
for (const c of [
  "\t",
  "\n",
  "\r",
  "\v",
  "\f",
  "\u00a0",
  "\u0085",
  "\u1680",
  "\u2000",
  "\u200b",
  "\u2028",
  "\u2029",
  "\u202f",
  "\u3000",
  "\ufeff",
  "\0",
  "𐀀",
])
  for (const v of [
    c + "2026-01-01",
    "2026-01-01" + c,
    "Jan" + c + "1" + c + "2026",
    "2026" + c + "01" + c + "01",
  ])
    add(v);
let state = 0x6d41ac23;
const random = (n) => {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return state % n;
};
const pieces = [
  "2026",
  "1970",
  "1",
  "00",
  "31",
  "99",
  "12",
  "60",
  "0000000000001",
  "-",
  "+",
  ":",
  ".",
  ",",
  "/",
  " ",
  "T",
  "Z",
  "GMT",
  "Jan",
  "PM",
  "junk",
  "(",
  ")",
  "\0",
  "\n",
  "\ufeff",
  "\u2028",
];
for (let n = 0; n < 6000; n++) {
  let text = "";
  for (let i = 0, count = 1 + random(9); i < count; i++)
    text += pieces[random(pieces.length)];
  add(text);
}
const payload = JSON.stringify(cases),
  hash = (b) => createHash("sha256").update(b).digest("hex");
execFileSync(
  "cargo",
  [
    "+1.100.0",
    "build",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    manifest,
    "--bin",
    "date-parse-parity",
  ],
  { stdio: "inherit", timeout: 600000 },
);
const metadata = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
        "--manifest-path",
        manifest,
      ],
      { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
    ),
  ),
  library = dateParseLibrary(metadata, manifest);
const binary = join(metadata.target_directory, "debug", "date-parse-parity");
const nodeDriver = `const fs=require('node:fs');const cases=JSON.parse(fs.readFileSync(0,'utf8'));console.log(JSON.stringify(cases.map(c=>{try{const v=Date.parse(c.value);return {value:Number.isFinite(v)?v:null};}catch(e){return {error:e.message};}})));`;
const zones = JSON.parse(
  process.env.DATE_PARSE_TIMEZONES ??
    '["UTC","America/Winnipeg","America/New_York","Australia/Lord_Howe","Pacific/Apia"]',
);
for (const TZ of zones) {
  const options = {
    encoding: "utf8",
    input: payload,
    maxBuffer: 64 * 1024 * 1024,
    timeout: 120000,
    env: { ...process.env, TZ },
  };
  const expected = JSON.parse(
      execFileSync(process.execPath, ["-e", nodeDriver], options),
    ),
    actual = JSON.parse(execFileSync(binary, [], options));
  assert.equal(actual.length, expected.length);
  const failures = [];
  for (let index = 0; index < cases.length; index++) {
    try {
      assert.deepEqual(actual[index], expected[index]);
    } catch {
      failures.push({
        case: cases[index],
        expected: expected[index],
        actual: actual[index],
      });
    }
  }
  if (failures.length) {
    console.error(
      JSON.stringify(
        { TZ, failures: failures.length, first: failures.slice(0, 12) },
        null,
        2,
      ),
    );
    throw Error("Original date parse mismatch in " + TZ);
  }
  console.log(
    JSON.stringify({
      TZ,
      cases: cases.length,
      result: "all actual Node/Rust timestamps and coercion errors match",
    }),
  );
}
const sourcePaths = [
  "scripts/date-parse-library.mjs",
  "scripts/verify-ecmascript-date-rust-parity.mjs",
  "rust/packages/ecmascript-date/Cargo.toml",
  "rust/packages/ecmascript-date/Cargo.lock",
  "rust/packages/ecmascript-date/src/lib.rs",
  "rust/packages/ecmascript-date/src/parser.rs",
  "rust/packages/ecmascript-date/src/system.rs",
  "rust/packages/ecmascript-date/src/bin/date-parse-parity.rs",
];
const receipt = {
  schemaVersion: 1,
  scope: "actual-retained-node-date-parse",
  cases: cases.length,
  timezones: zones,
  comparisons: cases.length * zones.length,
  fixtureSha256: hash(payload),
  node: process.versions,
  sourceSha256: Object.fromEntries(
    sourcePaths.map((p) => [p, hash(readFileSync(join(root, p)))]),
  ),
  execution: {
    manifestSha256: hash(readFileSync(manifest)),
    lockSha256: hash(readFileSync(join(dirname(manifest), "Cargo.lock"))),
    librarySource: library.source,
    libraryFiles: Object.fromEntries(
      ["Cargo.toml", "src/lib.rs", "src/parser.rs", "src/system.rs"].map(
        (p) => [p, hash(readFileSync(join(dirname(library.manifest_path), p)))],
      ),
    ),
  },
  platform: process.platform,
  architecture: process.arch,
};
if (process.env.DATE_PARSE_RECEIPT)
  writeFileSync(
    process.env.DATE_PARSE_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
  );
console.log(
  JSON.stringify({
    cases: cases.length,
    comparisons: receipt.comparisons,
    fixtureSha256: receipt.fixtureSha256,
  }),
);
