// Compare the saved website, including publication history, with the
// actual editor. All storage, membership and document reads are local.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  WEBSITE_THEMES, WEBSITE_INTENTS, WEBSITE_PAGE_TEMPLATES, WebsiteError,
} from "@ubeeq/core";
import { WebsiteService } from "@ubeeq/portability";
import { websitePreviewFixture } from "./website-preview-fixture.mjs";

const { website } = websitePreviewFixture([{ id: "image" }]);
const actor = { workspaceId: website.workspaceId, actorId: "editor" };
const cases = [];
function scenario(label, change, pass = true) {
  const request = {
    current: structuredClone(website), workspaceId: actor.workspaceId, websiteId: website.id,
    expectedRevision: website.revision, published: [],
    gallery: { id: "new", title: "New", kind: "works", slug: "new", parentId: "main", access: "free", publicationIds: [] },
  };
  change(request.current, request.gallery, request);
  cases.push({ label, request, pass });
}
const reject = (label, change) => scenario(label, change, false);
function page(site, id, slug = id) {
  const added = { ...site.pages[1], id, slug, documentId: "document-" + id };
  site.pages.push(added);
  return added;
}
const alias = (from, to = "/", status = 301) => ({ from, to, status });

scenario("child", () => {});
scenario("root without prior gallery", (site, gallery) => { delete gallery.parentId; delete site.namedGalleries; });
scenario("keep extensions", site => { site.notes = { retained: true }; });
scenario("supported contributions", site => { site.contributingCreatorIds = ["other"]; site.editingCreatorIds = ["other"]; });
scenario("editorial and menu parents differ", site => {
  const child = page(site, "child");
  child.parentId = "about";
  child.navigationParentId = null;
  page(site, "news").kind = "update";
});
scenario("public links", site => {
  site.footerLinks = [{ label: "Contact", url: "mailto:test@example.invalid" }];
  site.namedGalleries[1].purchaseLinks = [{ label: "Print", url: "https://example.invalid/?item=1" }];
  site.gallerySettings = [{ publicationId: "publication", slug: "one", destination: {
    destination: { mode: "connected", accountId: "account", destinationId: "space" },
    missing: "fallback", fallback: { mode: "manual", url: "https://example.invalid/" },
  } }];
});
scenario("selected embed", site => {
  site.embedding = { mode: "selected", pageId: "home", parentUrl: "https://example.invalid/start", sourceUrl: "https://example.invalid/site/",
    origins: ["https://example.invalid"], presentation: "content", height: 400, responsive: true };
});
scenario("reclaim older alias", site => {
  site.redirects.push(alias("/galleries/collections/photos/new/"), alias("INFO", "/about/", 308));
});
scenario("newest resource and older aliases", (site, _, req) => {
  const recent = structuredClone(site);
  recent.pages[1].slug = "then";
  recent.namedGalleries[0].slug = "before";
  recent.redirects = [alias("history", "/then/"), alias("/retired/", "/galleries/collections/before/all/")];
  const older = structuredClone(site);
  older.pages[1].slug = "start";
  older.redirects = [alias("/history/"), alias("/start-here/", "/start/")];
  req.published = [recent, older];
  site.redirects.push(alias("/then/", "/", 308));
});
scenario("reappearing gallery", (site, gallery, req) => {
  const older = structuredClone(site);
  older.namedGalleries.push({ ...gallery, slug: "formerly" });
  req.published = [older];
});
scenario("former draft has no alias", (site, _, req) => {
  const older = structuredClone(site);
  older.pages[1].state = "draft";
  older.pages[1].slug = "draft-only";
  req.published = [older];
});
scenario("Unicode gallery paths", (site, gallery) => { site.namedGalleries[0].slug = "藝術"; gallery.slug = "café"; });
for (const { id } of WEBSITE_INTENTS) scenario("purpose " + id, site => { site.intent = id; });
for (const { id } of WEBSITE_PAGE_TEMPLATES) scenario("template " + id, site => { site.pages[1].template = id; });
for (const { id } of WEBSITE_THEMES) {
  for (const colorMode of ["dark", "light", "system"]) {
    scenario(id + " " + colorMode, site => {
      site.theme = { id, version: "1", settings: { colorMode, font: "serif", showWordmark: true,
        ...(colorMode === "system" ? {} : { accentColor: colorMode === "dark" ? "#ffffff" : "#000000" }) } };
    });
  }
  reject(id + " unreadable text", site => { site.theme = { id, version: "1", settings: { accentColor: "#ffffff" } }; });
}
for (const slug of ["", "one/two", "LPT1", "prn", "%22", "a?b", "x#y", "name here", "..", "ALL", "x\\y", "x".repeat(1025)]) {
  reject("invalid slug " + slug.slice(0, 10), (_, gallery) => { gallery.slug = slug; });
}
for (const url of ["https://example.invalid/#token=value", "https://example.invalid/?%61pi-key=value",
  "https://example.invalid/?AUTH=key", "https://u@example.invalid/", "file:///tmp", "http://example.invalid/a b"]) {
  reject("invalid link " + url, site => { site.navigationLinks = [{ label: "Link", url }]; });
}
reject("site was deleted", site => { site.deletedAt = "2025-01-02"; });
reject("revision changed", (_, __, req) => { req.expectedRevision++; });
reject("duplicate id", (_, gallery) => { gallery.id = "all"; });
reject("unknown parent", (_, gallery) => { gallery.parentId = "outside"; });
reject("works parent", (_, gallery) => { gallery.parentId = "all"; });
reject("gallery limit", site => {
  for (let i = 2; i < 100; ++i) site.namedGalleries.push({ ...site.namedGalleries[1], id: "g" + i, slug: "g" + i });
});
reject("equivalent Unicode", (site, gallery) => { site.namedGalleries[1].slug = "cafe\u0301"; gallery.slug = "CAFÉ"; });
reject("long title", (_, gallery) => { gallery.title = "😃".repeat(61); });
reject("duplicate publication", site => { site.galleryPublicationIds.push("publication"); });
reject("gallery publication scope", site => { site.namedGalleries[1].publicationIds = ["other"]; });
reject("invalid selection", site => { site.gallerySettings = [{ publicationId: "other" }]; });
reject("missing fallback", site => { site.galleryDefault.missing = "fallback"; });
reject("foreign editor", site => { site.editingCreatorIds = ["other"]; });
reject("untrusted embed parent", site => {
  site.embedding = { mode: "selected", pageId: "home", parentUrl: "https://example.invalid/start",
    origins: ["https://different.invalid"], presentation: "full", height: 400 };
});
reject("wrong document scope", site => { site.pages[0].workspaceId = "other"; });
reject("invalid home", site => { site.pages[0].state = "draft"; });
reject("unknown template", site => { site.pages[0].template = "missing"; });
reject("page collision", site => { page(site, "other", "ABOUT"); });
reject("nested menu", site => {
  page(site, "level2").navigationParentId = "about";
  page(site, "level3").navigationParentId = "level2";
});
reject("reserved page namespace", site => { site.pages[1].slug = "assets"; });
reject("duplicate normalized alias", site => { site.redirects = [alias("/other"), alias("OTHER/")]; });
reject("unknown alias target", site => { site.redirects = [alias("alias", "/missing/")]; });
reject("reserved alias", site => { site.redirects = [alias("page/one")]; });

async function original(request) {
  const { current, expectedRevision, gallery, published } = request;
  let saved;
  const events = [];
  const service = new WebsiteService({
    membership: async () => ({ userId: actor.actorId, workspaceId: actor.workspaceId, role: "editor", status: "active" }),
    creatorIdentityAllowed: async (_, id) => id === current.creatorIdentityId,
    publishedWebsites: async () => published,
    store: {
      getWebsite: async () => current,
      getDocument: async (workspaceId, id) => ({ workspaceId, id }),
      saveWebsite: async (draft, expected) => { assert.equal(expected, current.revision); saved = draft; },
    },
    audit: async e => { events.push(e.action); },
  });
  try {
    const result = await service.save(actor, { ...current, revision: expectedRevision + 1,
      namedGalleries: [...current.namedGalleries ?? [], gallery] }, expectedRevision);
    assert.deepEqual(events, ["website.saved"]);
    assert.deepEqual(result, saved);
    return result;
  } catch (error) {
    if (!(error instanceof WebsiteError)) throw error;
    assert.equal(saved, undefined);
    assert.deepEqual(events, []);
    return null;
  }
}
const output = execFileSync("cargo", ["run", "--locked", "--offline", "--quiet",
  "--manifest-path", "rust/packages/website-drafts/Cargo.toml", "--example", "compare"], {
  encoding: "utf8", maxBuffer: 16 * 1024 * 1024, input: cases.map(({ request }) => JSON.stringify(request)).join("\n") + "\n",
}).trim().split("\n").map(line => JSON.parse(line));
assert.equal(output.length, cases.length);
for (const [index, { label, request, pass }] of cases.entries()) {
  const expected = await original(request);
  assert.equal(expected !== null, pass, label);
  assert.deepEqual(output[index], expected, label);
}
console.log("Compared", cases.length, "gallery draft saves and refusals with the original website editor.");
