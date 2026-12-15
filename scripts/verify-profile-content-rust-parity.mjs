// Exercise the built core and the locked Rust library with the same inputs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  sanitizeLimitedRichText, limitedRichTextToPlainText, normalizeProfileExternalLinks,
  normalizeContentSlug, normalizeSlugHistory, matchesContentSlug,
} from "@ubeeq/core";

const root = fileURLToPath(new URL("../", import.meta.url));
const cases = [], expected = [];
let repairedBoundaries = 0;
function checkMarkup(value, limit) {
  const html = sanitizeLimitedRichText(value, limit);
  // JS permits a lone UTF-16 surrogate after slice. Rust strings cannot
  // represent it. Count every such boundary explicitly.
  const wellFormed = html?.toWellFormed();
  if (wellFormed !== html) repairedBoundaries++;
  cases.push({ op: "markup", value, limit });
  expected.push([wellFormed ?? null, limitedRichTextToPlainText(value)]);
}
const tokens = [
  " <p id='a'>", "</P>", "<li>", "</li>", "<br>", "<Br />", "<br/ >",
  "<div>", "</div>", "<b>", "</strong>", "<em>", "</I>", "<u>", "</u>",
  "<i title='x'>", "<em/>", "<strong \uFEFF>", "<BR\u0085>", "<p-1>", "</p_>",
  "<img src='x'>", " &LT;b&amp;#39;&gt; ", "&#0039;", "&aPos;", "&NBSP;",
  "&amp;amp;", "&AMP;quot;", "&", "  ", "é", "a", "a<", ">", "🌊", "<unclosed", "e\u0301",
];
for (const token of tokens) {
  for (const limit of [0, 1, 3, 12, 5000]) checkMarkup("  " + token + " 🪴" + token, limit);
}
// Include adjacent malformed tokens, nested escaping and repeated breaks.
let seed = 7301;
for (let i = 0; i < 1024; i++) {
  let value = "";
  for (let j = 0; j < 14; j++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    value += tokens[seed % tokens.length];
  }
  checkMarkup(value, i % 47);
}
for (const value of ["", " \uFEFF", "🌊", "abc<br><br><br>", "<div><b>text</b></div>", "x".repeat(4999) + "🌊"]) {
  checkMarkup(value, 5000);
}

const history = ["", "snow", "Snow", " Snow--Day ", "other", "雪", " repeated", "Repeated"];
for (const value of ["", "   ", "🌊", "SNOW DAY", "primary", "snow", "École", "Kite", "İce", "12-b", "a----", "new__entry", "a".repeat(119) + " b"]) {
  for (const limit of [undefined, 1, 2, 3, 5, 120]) {
    const normalize = input => normalizeContentSlug(input, { maxLength: limit, fallback: "no-label" });
    cases.push({ op: "slug", value, limit, history });
    expected.push([normalize(value), normalizeSlugHistory(history, normalize),
      matchesContentSlug({ slug: "primary", slugHistory: history }, value, normalize)]);
  }
}
const domainsByLabel = { Gallery: ["example.org", "gallery.example"], News: ["news.example"] };
const urls = [
  " https://EXAMPLE.org:443/hello world?a=1 ", "https://sub.example.org/p",
  "https://notexample.org", "https://example.org.test", "http://gallery.example",
  "http://user:secret@example.org", "http://user@example.org", "https://news.example/post#x",
  "https://☀.example.org", "//example.org", "file:///local", "mailto:item@example.org",
  "https://[::1]/", "https://example.org/" + "a".repeat(1050), "https://example.org:invalid",
];
for (const custom of [true, false]) {
  for (const value of [null, {}, [], [null, [], 4, {}, { url: "ftp://example.org" }],
    ...["Gallery", " nEws ", "GALLERY", "Other", "", "x".repeat(85), 3].map(
      label => urls.map(url => ({ label, url }))),
    ...urls.map(url => [{url}])]) {
    for (const limit of [undefined, 0, 1, 20]) {
      cases.push({ op: "links", custom, limit, value });
      expected.push(normalizeProfileExternalLinks(value, { allowCustom: custom, domainsByLabel, maxLinks: limit }));
    }
  }
}

const actual = JSON.parse(execFileSync("cargo", ["run", "--offline", "--locked", "--quiet",
  "--manifest-path", "rust/packages/profile-content/Cargo.toml", "--example", "compare"],
  { cwd: root, input: JSON.stringify(cases), encoding: "utf8", maxBuffer: 8 * 1024 * 1024 }));
assert.equal(actual.length, expected.length);
for (const [index, item] of actual.entries()) {
  assert.deepEqual(item, expected[index], "Profile case " + index + " " + JSON.stringify(cases[index]).slice(0, 180));
}
assert.ok(repairedBoundaries > 0);
console.log("Compared", cases.length, "profile cases including", repairedBoundaries, "split UTF-16 boundaries.");
