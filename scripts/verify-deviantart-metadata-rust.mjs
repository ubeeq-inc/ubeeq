// Compare public metadata contracts using synthetic local HTML and form data.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  DEVIANTART_GALLERY_CAPABILITIES,
  deviantArtGalleryCreateForm,
  deviantArtGalleryPublicationForm,
  DeviantArtGalleryError,
  parseDeviantArtPublicAiLabels,
} from "../packages/integrations/dist/index.js";
const cases = [{ operation: "capabilities" }],
  expected = [DEVIANTART_GALLERY_CAPABILITIES];
const labels = (html, url) => {
  cases.push({ operation: "read", html, url });
  expected.push(parseDeviantArtPublicAiLabels(html, url));
};
const base = "https://artist.deviantart.com/art/midnight-123";
const target = {
  deviationId: 123,
  isAiGenerated: true,
  isAiUseDisallowed: false,
};
const record = JSON.stringify(target);
const unrelated = JSON.stringify({
  ...target,
  deviationId: 1234,
  isAiGenerated: false,
});
const escaped = (value) => value.replaceAll('"', '\\"');
for (const generation of [true, false, undefined, "false", 0, null]) {
  for (const rights of [true, false, undefined, "true", 1, null]) {
    const entry = JSON.stringify({
      deviationId: 123,
      title: "Some } braces {",
      details: { isAiGenerated: false },
      isAiGenerated: generation,
      isAiUseDisallowed: rights,
    });
    for (const html of [
      entry,
      escaped(entry),
      unrelated + entry + unrelated,
      entry + entry,
      entry + record,
      record + entry,
    ]) {
      labels(html, base);
      labels(html, base + "/?id=999#detail");
    }
  }
}
for (const html of [
  "",
  "no state",
  "{}",
  unrelated,
  record.slice(0, -1),
  record + record.slice(0, -1),
  record + escaped(record),
  '{"deviationId":"123","isAiGenerated":true}',
  '{"deviationId":123,"isAiGenerated":false,}',
  '{ "deviationId"  : 123, "isAiGenerated": false}',
  '{"other":1,"deviationId":123,"isAiGenerated":false}',
  '{"deviationId":123,"nested":{"isAiGenerated":true}}',
  '{"deviationId":123,"isAiGenerated":true,"deviationId":1}',
  JSON.stringify({
    deviationId: 123,
    title: "a".repeat(5000),
    isAiGenerated: false,
  }),
  JSON.stringify({
    deviationId: 123,
    title: "🌲".repeat(2450),
    isAiGenerated: true,
  }),
  JSON.stringify({
    deviationId: 123,
    title: "🌲".repeat(2490),
    isAiGenerated: true,
  }),
]) {
  for (const url of [
    base,
    base + "/",
    base + "4",
    "https://DEVIANTART.COM/title-123",
    "http://deviantart.com/art/item-123",
    "https://deviantart.com.example.test/item-123",
    "https://notdeviantart.com/item-123",
    "https://deviantart.com/title?item=-123",
    "bad",
  ]) {
    labels(html, url);
  }
}
for (const id of [
  "123",
  "0123",
  "0",
  "9007199254740992",
  "9007199254740993",
  "12345678901234567890123",
]) {
  labels(
    '{"deviationId":' + id + ',"isAiGenerated":true}',
    "https://deviantart.com/work-" + id,
  );
}
const form = (sample, make) => {
  cases.push(sample);
  try {
    expected.push({ form: make().toString() });
  } catch (error) {
    assert(error instanceof DeviantArtGalleryError);
    expected.push({ code: error.code, message: error.message });
  }
};
const id = "00112233-4455-6677-8899-AABBCCDDEEFF";
for (const name of [
  undefined,
  null,
  0,
  "",
  "  ",
  " x & +~* ",
  "\uFEFF Folder \uFEFF",
  "\u0085",
  "a\n",
  "\u0000x",
  "x\u007f",
  "🌳".repeat(25),
  "🌳".repeat(26),
  "a".repeat(51),
]) {
  for (const kind of [
    undefined,
    null,
    "regular",
    "watchers_only",
    "premium",
    "other",
  ]) {
    const value = { name, kind };
    form({ operation: "create", value }, () =>
      deviantArtGalleryCreateForm(value),
    );
  }
}
for (const description of [
  undefined,
  null,
  false,
  "",
  "+&~\n",
  "x".repeat(10000),
  "🌳".repeat(5001),
]) {
  for (const parentFolderId of [
    undefined,
    null,
    "",
    id,
    id.toLowerCase(),
    id + "x",
    id.replace("-", " "),
  ]) {
    const value = { name: "Night", description, parentFolderId };
    form({ operation: "create", value }, () =>
      deviantArtGalleryCreateForm(value),
    );
  }
}
for (const feature of [true, false]) {
  for (const ids of [
    [],
    [""],
    [" "],
    ["a "],
    [" A"],
    ["x", "A", "x", "a"],
    ["?+ ~&"],
    ["🌳".repeat(101)],
    ["雪", id],
    Array(160).fill("gallery"),
    Array(161).fill("gallery"),
    Array.from({ length: 160 }, (_, i) => String(i)),
  ]) {
    form({ operation: "publish", ids, feature }, () =>
      deviantArtGalleryPublicationForm(ids, feature),
    );
  }
}
const replies = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/integrations/deviantart-metadata/Cargo.toml",
      "--example",
      "compare",
    ],
    {
      cwd: fileURLToPath(new URL("../", import.meta.url)),
      input: JSON.stringify(cases),
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
      env: { ...process.env, CARGO_NET_OFFLINE: "true" },
    },
  ),
);

assert.equal(replies.length, expected.length);
for (const [i, item] of expected.entries()) {
  assert.equal(
    JSON.stringify(replies[i]),
    JSON.stringify(item),
    "DeviantArt metadata or form mismatch at case " + i,
  );
}
console.log("Matched", cases.length, "DeviantArt label and gallery cases.");
