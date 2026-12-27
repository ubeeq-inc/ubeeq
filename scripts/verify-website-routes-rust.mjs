// Local synthetic website revisions. Compare both stable error codes and
// user-visible diagnostics with the original core, including error precedence.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  WEBSITE_THEMES,
  WEBSITE_PAGE_TEMPLATES,
  WEBSITE_INTENTS,
  websitePath,
  websiteExternalUrl,
  websiteEmbeddingOrigins,
  websiteFrameAncestors,
  websiteEmbedCode,
  websiteNamedGalleryPath,
  resolveWebsiteGallery,
  websiteRoutes,
  websiteHistoricalRedirects,
  WebsiteError,
} from "../packages/core/dist/index.js";

const cases = [];
const add = (op, value, extras = {}) => cases.push({ op, value, ...extras });
const page = (id, state = "ready", kind = "page") => ({
  id,
  workspaceId: "workspace",
  websiteId: "site",
  documentId: "doc-" + id,
  title: id,
  revision: 1,
  state,
  kind,
  order: 1,
  slug: kind === "home" ? "" : id,
  navigation: true,
});
const pages = [
  page("home", "ready", "home"),
  page("main"),
  { ...page("nested"), parentId: "main", slug: "Étude" },
  page("last", "ready", "update"),
  page("draft", "draft"),
  page("old", "archived"),
];
const cards = [
  {
    publicationId: "pub",
    slug: "winter",
    previewAssetId: "asset:1",
    description: "A landscape",
  },
];
const group = {
  kind: "galleries",
  id: "sets",
  slug: "prints",
  title: "Prints",
  access: "free",
  publicationIds: [],
};
const gallery = {
  kind: "works",
  id: "collection",
  slug: "night",
  title: "Night",
  access: "preview",
  parentId: "sets",
  publicationIds: ["pub"],
};
const site = {
  id: "site",
  workspaceId: "workspace",
  creatorIdentityId: "creator",
  title: 'A & "B" <notes>',
  revision: 7,
  locale: "fr-CA",
  basePath: "/photos",
  mediaMode: "bundled",
  homePageId: "home",
  theme: { id: "neutral", version: "1", settings: {} },
  pages,
  galleryPublicationIds: ["pub", "second"],
  galleryDefault: { destination: { mode: "local" } },
  gallerySettings: cards,
  namedGalleries: [group, gallery],
  redirects: [],
};
const selected = {
  mode: "selected",
  origins: ["https://example.test"],
  pageId: "nested",
  presentation: "content",
  height: 640,
};
const destination = {
  mode: "connected",
  destinationId: "target",
  accountId: "account",
};
const pathTests = [
  "",
  "/",
  "///",
  "main",
  "/MANY///photos/",
  "A\u030A/雪/９",
  "ñ",
  "שנת",
  "ΟΣ",
  "ΩⅣ/③_2",
  "a-b",
  "İ",
  "_bad",
  "1_",
  "-start",
  "a.b",
  "~",
  "//../",
  "./",
  "é%20",
  "a\\b",
  "a b",
  "hello?",
  "what#",
  "a\u007f",
  "a\u200c",
  "some:thing",
  "\0",
  "abc+xyz",
  "a\u0345\u0300",
  "a\u05b0",
  "cat/📷",
  "1".repeat(1024),
  "1".repeat(1025),
  "𐐀".repeat(512),
  "𐐀".repeat(513),
  "CON",
  "prn",
  "Aux",
  "NUL",
  "COM1",
  "lpt1",
  "com2",
  "lpt2",
  "galleries/collections/works",
];
for (const input of pathTests) add("path", input);
const origin = "https://example.test";
const urls = [
  origin,
  origin + "/post#heading",
  origin + "/?second=one&piece=3",
  "http://EXAMPLE.test:80/a",
  "mailto:team@example.test",
  "//invalid",
  "contact us",
  "https://user@example.test",
  "https://:p@example.test",
  "ftp://example.test",
  "http://[::1]:444/path",
  "javascript:alert(0)",
  "http:/site.test",
  "https://例え.test/é",
  "https://www.test/a\\x",
  "http://127.0.0.1:4100/",
  "",
  origin + "/%2F",
  'https://example.test/a"b',
  "x".repeat(2050),
  "https://example.test/\nfoo",
  origin + "/?a=secret",
  origin + "/#token",
];
for (const key of [
  "token",
  "sig",
  "key",
  "api_key",
  "API-Key",
  "apiKey",
  "X-Amz-Date",
  "password",
  "sEcReT",
  "AuthoriZation",
  "auth",
  "credential",
  "foo_signature",
  "notatoken",
  "%74oken",
  "mySig",
  "keyboard",
  "x-amazing",
]) {
  urls.push(
    origin + "/?one=x&" + key + "=test",
    origin + "/page#" + key + "=test",
  );
}
for (const url of urls)
  for (const contact of [false, true]) add("url", url, { contact });
for (const rows of [
  null,
  [],
  [origin],
  Array(11).fill(origin),
  [origin, origin.toUpperCase(), "http://[::1]:5000", origin + "/"],
  [1],
  ["https://a,b.test"],
  ["https://bad_name.test"],
  ["https://*.example.test"],
  ["data:text/plain"],
  ["https://name@example.test"],
  [origin + "/path"],
  [origin + "/?q=1"],
  [origin + "/#one"],
  ["https://example.test:443/"],
  ["https://a\u00a0.test"],
  ["https://é.test"],
  Array.from(
    { length: 10 },
    (_, i) => "https://" + i + "x".repeat(60) + ".test",
  ),
  ["https://inva;lid.test"],
  ["http://invalid-"],
]) {
  add("origins", rows);
  add("ancestors", { ...selected, origins: rows });
}
for (const mode of ["disabled", "any", "invalid"])
  add("ancestors", { mode, origins: [] });
for (const pageId of ["home", "nested", "last"])
  for (const responsive of [true, false]) {
    for (const address of [
      origin + "/path/",
      origin + "/",
      origin + "/x",
      origin + "/?one=2",
      origin + "/path/#one",
      origin + "/?key=bad",
    ]) {
      add("embed", address, {
        site: { ...site, embedding: { ...selected, pageId, responsive } },
      });
    }
  }
add("embed", origin + "/", { site });
for (const item of [
  group,
  gallery,
  { ...gallery, parentId: "gone" },
  { ...gallery, slug: "á" },
])
  add("gallery", item, { site });

const review = (patch = {}) =>
  cases.push({ op: "routes", site: { ...site, ...patch } });
review();
for (const patch of [
  { id: "" },
  { workspaceId: "" },
  { creatorIdentityId: "" },
  { revision: 0 },
  { revision: 5.5 },
  { revision: 2 ** 53 },
  { title: " " },
  { locale: "fr_CA" },
  { locale: "EN" },
  { locale: "zh-Hant-TW" },
  { locale: "e" },
  { locale: "aaaa" },
  { contributingCreatorIds: ["creator"] },
  { contributingCreatorIds: ["x", "x"] },
  { contributingCreatorIds: ["bad!"] },
  { contributingCreatorIds: Array.from({ length: 51 }, (_, i) => "c" + i) },
  { contributingCreatorIds: ["x", "y"], editingCreatorIds: ["y"] },
  { editingCreatorIds: ["x"] },
  { contributingCreatorIds: ["x"], editingCreatorIds: ["x", "x"] },
  { publicBaseUrl: "https://example.test/path" },
  { publicBaseUrl: origin },
  { publicBaseUrl: origin + "?other=1" },
  { basePath: "../path" },
  { mediaMode: "private" },
  { navigationLinks: [{ label: "", url: origin }] },
  { footerLinks: [{ label: "Email", url: "mailto:user@example.test" }] },
  { navigationLinks: [{ label: "Archive", url: origin + "/?auth=hidden" }] },
  { intent: "other" },
  { theme: { ...site.theme, id: "unknown" } },
  { theme: { ...site.theme, version: 2 } },
  ...WEBSITE_INTENTS.map(({ id }) => ({ intent: id })),
])
  review(patch);
for (const { id } of WEBSITE_THEMES)
  for (const colorMode of ["light", "dark", "system"]) {
    for (const accentColor of [
      "#000000",
      "#ffffff",
      "#336699",
      "#767676",
      "#757575",
      "#888888",
      "#444444",
      "#bd93f9",
    ]) {
      review({
        theme: { id, version: "1", settings: { colorMode, accentColor } },
      });
    }
  }
for (const settings of [
  { unexpected: true },
  { showCopyright: 1 },
  { showWordmark: "no" },
  { headerLayout: "tall" },
  { footerLayout: "tall" },
  { font: "mono" },
  { width: "full" },
  { colorMode: "unknown" },
  { accentColor: "#zzz" },
  { accentColor: "#e9éabc" },
  { accentColor: "#f80" },
  {
    showCopyright: false,
    showWordmark: true,
    width: "wide",
    font: "serif",
    headerLayout: "stacked",
    footerLayout: "minimal",
  },
  ...[
    "membershipUrl",
    "memberAccountUrl",
    "mailingListUrl",
    "bookingUrl",
    "clientGalleryUrl",
    "trailerUrl",
    "podcastFeedUrl",
    "sponsorshipUrl",
    "inquiryUrl",
    "ticketsUrl",
    "courseUrl",
    "storeUrl",
    "audioUrl",
    "releaseUrl",
    "merchandiseUrl",
  ].map((k) => ({ [k]: origin + "/?secret=value" })),
])
  review({ theme: { ...site.theme, settings } });
for (const patch of [
  {},
  { height: 199 },
  { height: 2000 },
  { height: 2001 },
  { height: 201.5 },
  { pageId: "draft" },
  { responsive: 1 },
  { mode: "disabled", pageId: "missing" },
  { mode: "invalid" },
  { presentation: "shell" },
  { parentUrl: origin + "/allowed" },
  { sourceUrl: "http://example.test/" },
  { sourceUrl: origin + "/gallery/" },
  { sourceUrl: origin + "/x" },
  { sourceUrl: origin + "/?q=1" },
  { parentUrl: "https://other.test" },
  { parentUrl: origin + "/#hash" },
  { parentUrl: 3 },
  { origins: [] },
  { origins: [origin + "/path"] },
]) {
  review({ embedding: { ...selected, ...patch } });
}
for (const galleryDefault of [
  { destination },
  { destination: {} },
  { destination: { mode: "manual", url: "bad" } },
  { destination: { mode: "connected" } },
  { destination, missing: "guess" },
  { destination, missing: "fallback" },
  { destination, fallback: { mode: "no" } },
  { destination, missing: "omit" },
  {
    destination,
    missing: "fallback",
    fallback: { mode: "manual", url: origin },
  },
])
  review({ galleryDefault });
for (const setting of [
  { publicationId: "outside" },
  { description: "💡".repeat(2501) },
  { description: "💡".repeat(2500) },
  { previewAssetId: "bad space" },
  { previewAssetId: "x".repeat(161) },
  { destination: { destination: { mode: "manual", url: origin } } },
  {
    destination: {
      destination: { mode: "connected", accountId: "", destinationId: "group" },
    },
  },
  { slug: "abc/xyz" },
  { slug: "%" },
  { canonicalUrl: "https://bad@site.test" },
])
  review({ gallerySettings: [{ ...cards[0], ...setting }] });
review({ gallerySettings: cards.concat(cards) });
review({ namedGalleries: [group, group] });
review({
  namedGalleries: Array.from({ length: 101 }, (_, i) => ({
    ...group,
    id: "g" + i,
    slug: "g" + i,
  })),
});
for (const change of [
  { id: "bad?" },
  { title: " " },
  { title: "x".repeat(121) },
  { slug: "" },
  { slug: "a/b" },
  { slug: ".." },
  { hostingTargetId: "" },
  { hostingTargetId: "a".repeat(201) },
  { kind: "wrong" },
  { access: "unsupported" },
  { publicationIds: ["pub", "pub"] },
  { publicationIds: ["foreign"] },
  { parentId: "missing" },
  { parentId: "collection" },
  { parentId: null, slug: "PRINTS" },
  { kind: "galleries" },
  { kind: "galleries", parentId: null },
  { purchaseText: "x".repeat(1001) },
  { externalLinksText: 23 },
  { purchaseLinks: Array(11).fill({}) },
  { externalLinks: [{ label: "", url: origin }] },
  {
    purchaseLinks: [{ label: "Buy", url: origin, priceText: "x".repeat(121) }],
  },
  { purchaseLinks: [{ label: "Print", url: origin, priceText: "20" }] },
  { externalLinks: [{ label: "Go", url: "data:text/plain" }] },
  { externalLinks: [{ label: "Review", url: origin + "?token=a" }] },
])
  review({ namedGalleries: [group, { ...gallery, ...change }] });
review({ pages: [] });
review({ pages: [...pages, pages[0]] });
review({ homePageId: "main" });
review({ galleryPublicationIds: ["pub", "pub"] });
const patchPage = (id, patch) =>
  review({ pages: pages.map((p) => (p.id === id ? { ...p, ...patch } : p)) });
for (const patch of [
  { websiteId: "x" },
  { workspaceId: "y" },
  { documentId: "" },
  { title: " " },
  { revision: 0 },
  { order: "1" },
  { kind: "none" },
  { state: "hidden" },
  { heading: null },
  { showHeading: "no" },
  { template: "unsupported" },
  ...WEBSITE_PAGE_TEMPLATES.map((t) => ({ template: t.id })),
  { coverPosition: { x: 0, y: 1 } },
  { coverPosition: { x: -0.1, y: 0 } },
  { backgroundPosition: { y: 1 } },
  { coverAssetId: 3 },
  { backgroundAssetId: "a.b" },
  { footerNavigation: 1 },
  { navigationOrder: -1 },
  { footerNavigationOrder: 2.1 },
  { navigationParentId: "main" },
  { footerNavigationParentId: "missing" },
  { navigationParentId: null },
  { canonicalUrl: "file:///bad" },
  { parentId: "home" },
  { parentId: "last" },
  { parentId: "missing" },
  { parentId: "old" },
  { parentId: "nested" },
  { parentId: "main" },
  { parentId: "draft" },
  { slug: "" },
  { slug: "a/b" },
  { slug: "galleries" },
  { slug: "updates" },
  { slug: "EMBED" },
  { slug: "Assets" },
  { slug: "page" },
  { slug: "Draft" },
  { slug: "Écriture" },
])
  patchPage("main", patch);
patchPage("last", { parentId: "main" });
patchPage("home", { state: "draft" });
patchPage("home", { slug: "home" });
patchPage("draft", { parentId: "nested", navigation: false });
patchPage("draft", { navigationParentId: "nested" });
patchPage("main", { navigationParentId: "nested" });
for (const [from, to, status = 301] of [
  ["/go", "/"],
  ["/here", "/main/étude", 308],
  ["/go", "/draft"],
  ["/one", "/updates/last"],
  ["/two", "/galleries/collections/prints/night"],
  ["/go", "/galleries/collections/prints"],
  ["/go", origin],
  ["/go", origin + "?api_key=1"],
  ["/main", "/"],
  ["/", "/"],
  ["/go", "/go"],
  ["/go", "/", 302],
  ["/assets/linked", "/"],
  ["/galleries/wrong", "/"],
  ["/galleries/collections/x/y/z", "/"],
  ["/galleries/collections/x/y", "/"],
  ["/galleries/collections/prints", "/"],
  ["/updates", "/"],
  ["/updates/old", "/"],
  ["/updates/past/x", "/"],
  ["/go", "/missing"],
  ["%23", "/"],
  ["/good", "/?bad"],
])
  review({ redirects: [{ from, to, status }] });
review({
  redirects: [
    { from: "old-path", to: "/", status: 308 },
    { from: "OLD-PATH", to: "/main", status: 301 },
  ],
});
const mapping = {
  workspaceId: site.workspaceId,
  publicationId: "pub",
  destinationId: "target",
  accountId: "account",
  publicUrl: origin + "/p",
};
for (const value of [
  {},
  { premium: true },
  { publicAssetIds: [] },
  { generateLocal: true },
  { workspaceId: "elsewhere" },
  { publicationId: "elsewhere" },
]) {
  for (const rule of [
    site.galleryDefault,
    { destination },
    { destination: { ...destination, spaceId: "space" } },
    { destination, missing: "omit" },
    { destination, missing: "fallback", fallback: { mode: "local" } },
    { destination: { mode: "manual", url: origin + "/manual" } },
    { destination: { mode: "unknown" } },
  ]) {
    for (const mappings of [
      [],
      [mapping],
      [mapping, mapping],
      [{ ...mapping, spaceId: "space" }],
      [{ ...mapping, accountId: "other" }],
      [{ ...mapping, publicationId: "other" }],
      [{ ...mapping, workspaceId: "other" }],
      [{ ...mapping, publicUrl: origin + "?secret=a" }],
    ]) {
      add(
        "resolve",
        {
          workspaceId: site.workspaceId,
          publicationId: "pub",
          slug: "winter",
          publicAssetIds: ["asset"],
          destination: rule,
          ...value,
        },
        { site, mappings },
      );
    }
  }
}
// Only confirmed public paths become aliases. Try changes to editable drafts,
// moved galleries, reused paths and retired release snapshots independently.
const alias = (from, to, status = 308) => ({ from, to, status });
const saved = {
  ...site,
  pages: pages.map((p) => (p.id === "main" ? { ...p, slug: "before" } : p)),
  namedGalleries: [group, { ...gallery, slug: "dawn" }],
  redirects: [
    alias("More", "/before"),
    alias("/Older/", "/galleries/collections/prints/dawn"),
    alias("outside", "https://example.test/then"),
  ],
};
const release = {
  ...saved,
  pages: pages.map((p) => (p.id === "main" ? { ...p, slug: "earlier" } : p)),
  redirects: [
    alias("/edition", "/earlier"),
    alias("/mirror", "/galleries/collections/prints/dawn"),
    alias("/offsite", "https://example.test/"),
  ],
};
const reused = {
  ...release,
  pages: [...pages, page("earlier")],
  redirects: [alias("/edition", "/main")],
};
const variants = [
  {},
  { redirects: saved.redirects },
  { redirects: [alias("main", "/")] },
  { redirects: [alias("More", "/main/")] },
  { redirects: [alias("same", "/"), alias("/Same/", "/else/")] },
  { redirects: [alias("/../", "/")] },
  {
    pages: pages.filter((p) => p.id !== "main" && p.id !== "nested"),
    redirects: saved.redirects,
  },
  { pages: [...pages, page("earlier", "draft")], redirects: saved.redirects },
  { pages: [...pages, page("more")], redirects: saved.redirects },
  {
    namedGalleries: [{ ...group, slug: "another" }, gallery],
    redirects: saved.redirects,
  },
  { namedGalleries: [group], redirects: saved.redirects },
  {
    pages: pages.map((p) => (p.id === "main" ? { ...p, slug: "earlier" } : p)),
  },
  { pages: pages.map((p) => (p.id === "main" ? { ...p, slug: "before" } : p)) },
  { pages: pages.map((p) => (p.id === "main" ? { ...p, slug: "" } : p)) },
];
for (const patch of variants) {
  for (const previous of [undefined, site, saved]) {
    for (const published of [
      [],
      [site],
      [saved],
      [release],
      [reused, release, saved],
      [release, saved, reused, release],
      [
        { ...release, workspaceId: "other", pages: [] },
        { ...release, id: "other", pages: [] },
      ],
      [{ ...release, pages: [] }],
      [{ ...release, redirects: [alias("/%", "/earlier")] }],
    ]) {
      cases.push({
        op: "history",
        site: { ...site, ...patch },
        previous,
        published,
      });
    }
  }
}
function expected({ op, value, site, contact, mappings, previous, published }) {
  switch (op) {
    case "path":
      return websitePath(value);
    case "url":
      return websiteExternalUrl(value, contact);
    case "origins":
      return websiteEmbeddingOrigins(value);
    case "ancestors":
      return websiteFrameAncestors(value);
    case "gallery":
      return websiteNamedGalleryPath(site, value);
    case "embed":
      return websiteEmbedCode(site, value);
    case "resolve":
      return resolveWebsiteGallery(site, value, mappings);
    case "history":
      return websiteHistoricalRedirects(site, previous, published);
    case "routes":
      return [...websiteRoutes(site)];
    default:
      assert.fail("unknown operation " + op);
  }
}
const processResult = spawnSync(
  "cargo",
  [
    "run",
    "--offline",
    "--locked",
    "--quiet",
    "--manifest-path",
    "rust/packages/website-routes/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: cases.map((c) => JSON.stringify(c)).join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  },
);
assert.equal(
  processResult.status,
  0,
  processResult.error?.message ?? processResult.stderr,
);
const results = processResult.stdout
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(results.length, cases.length);
const errors = new Set();
const passed = new Set();
let accepted = 0;
for (const [i, row] of cases.entries()) {
  let wanted;
  try {
    wanted = { value: expected(row) };
    passed.add(row.op);
    accepted++;
  } catch (e) {
    assert(
      e instanceof WebsiteError,
      "expected a typed error in " + row.op + " " + i + " " + e,
    );
    wanted = { code: e.code, message: e.message };
    errors.add(e.code);
  }
  assert.deepEqual(
    results[i],
    JSON.parse(JSON.stringify(wanted)),
    row.op + " fixture " + i,
  );
}
assert.equal(passed.size, 9);
assert(errors.size >= 22);
console.log(
  "Compared",
  cases.length,
  "website cases across",
  passed.size,
  "core helpers,",
  accepted,
  "accepted and",
  cases.length - accepted,
  "rejected with",
  errors.size,
  "different error codes.",
);
