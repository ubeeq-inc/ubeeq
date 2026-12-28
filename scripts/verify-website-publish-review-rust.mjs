// The real editor and publisher produce the oracle record. Only the
// authentication, policy, clock, provider validation and storage ports are local.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  WebsiteService,
  WebsitePublishingService,
  websiteDigest,
} from "@ubeeq/portability";
import { websitePreviewFixture } from "./website-preview-fixture.mjs";
const actor = { workspaceId: "workspace", actorId: "actor" };
const now = Date.parse("2026-12-31T23:57:02.045Z");
const bytes = Uint8Array.from([12, 0, 255, 186]);
const target = {
  id: "one",
  revision: 5,
  workspaceId: "workspace",
  websiteId: "site",
  family: "storage",
  adapterId: "local",
  accountId: "test",
  config: { private: "private-fixture" },
};
const connection = {
  id: "link",
  workspaceId: "workspace",
  family: "storage",
  accountId: "test",
  state: "connected",
  revision: 12,
  credentialReference: "private-fixture",
};
const snapshot = websitePreviewFixture([
  {
    id: "image",
    workspaceId: "workspace",
    revision: 9,
    checksum: websiteDigest(bytes),
    mimeType: "image/png",
    approvedPublic: true,
    metadataStripped: true,
    alt: "Image",
  },
]);
snapshot.dependencies.push(
  { kind: "policy", id: "renderer", revision: "one" },
  { kind: "publication", id: "publication", revision: "1:captured" },
);
const limits = {
  apiVersion: "1",
  export: false,
  maxPages: 5,
  maxAssets: 30,
  maxBytes: 2000000,
  deploymentAdapters: [],
};
const initial = {
  now,
  policy: "public-3",
  current: snapshot.website,
  snapshot,
  sizes: { image: bytes.length },
  limits,
  destinations: [{ target }],
};
const cases = [];
function scenario(label, mutate = () => {}, error) {
  const request = JSON.parse(JSON.stringify(initial));
  mutate(request);
  cases.push({ label, request, error });
}
scenario("public rendition");
scenario("two targets with an explicit binding", (v) => {
  v.destinations.push({
    target: { ...target, id: "two", connectionId: "link" },
    connection,
  });
  v.binding = { id: "destination", revision: 2 };
});
scenario("policy revision", (v) => (v.policy = "public-4"));
scenario("unchanged numeric and non-BMP key order", (v) => {
  v.snapshot.documents[0].blocks[0].data = {
    10: "ten",
    2: "two",
    "01": "first",
    "🌏": 1e-7,
    "\uE000": 1e21,
    low: 0.000001,
    fraction: 0.125,
  };
});
for (const extra of [0, -1]) {
  scenario(
    extra === 0 ? "exact UTF-8 byte budget" : "one extra byte",
    (v) => {
      v.snapshot.documents[0].blocks[0].data = {
        offsets: [1e-6, 1e20, 1e21],
        caption: "🌍",
      };
      const s = v.snapshot;
      v.limits.maxBytes =
        [s.website, {}, ...s.documents, ...s.galleries].reduce(
          (n, r) => n + Buffer.byteLength(JSON.stringify(r)),
          bytes.length,
        ) + extra;
    },
    extra === 0 ? undefined : "quota_exceeded",
  );
}
scenario("approved identities", (v) => {
  v.snapshot.creatorIdentities = [{ id: "creator", title: "Creator" }];
  v.snapshot.copyrightYear = 2026;
});
scenario("source revision", (v) => v.snapshot.galleries[0].revision++);
scenario(
  "explicit public links",
  (v) =>
    (v.snapshot.mailingList = {
      signupUrl: "https://example.invalid/signup",
      submitUrl: "https://example.invalid/list",
      consentText: "Send updates",
      offers: [],
    }),
);
scenario("invalid year", (v) => (v.snapshot.copyrightYear = 0), "invalid_year");
scenario(
  "site changed",
  (v) => v.snapshot.website.revision++,
  "snapshot_changed",
);
scenario("stale revision", (v) => v.current.revision++, "revision_conflict");
scenario(
  "creator missing from website",
  (v) => (v.snapshot.creatorIdentities = [{ id: "other", title: "Creator" }]),
  "invalid_contributors",
);
scenario("zero byte limit", (v) => (v.limits.maxBytes = 0), "invalid_limits");
scenario("source over quota", (v) => (v.limits.maxBytes = 1), "quota_exceeded");
scenario("pages over quota", (v) => (v.limits.maxPages = 1), "quota_exceeded");
scenario(
  "schema version",
  (v) => (v.snapshot.apiVersion = "2"),
  "unsupported_schema",
);
scenario(
  "foreign website",
  (v) => (v.destinations[0].target.websiteId = "different"),
  "foreign_reference",
);
scenario(
  "duplicate target",
  (v) => v.destinations.push(v.destinations[0]),
  "invalid_targets",
);
scenario("empty targets", (v) => (v.destinations = []), "invalid_targets");
scenario(
  "too many targets",
  (v) =>
    (v.destinations = Array.from({ length: 21 }, (_, i) => ({
      target: { ...target, id: String(i) },
    }))),
  "invalid_targets",
);
for (const [field, value] of [
  ["accountId", "another"],
  ["family", "another"],
  ["state", "revoked"],
]) {
  scenario(
    "connection " + field,
    (v) =>
      (v.destinations = [
        {
          target: { ...target, connectionId: "link" },
          connection: { ...connection, [field]: value },
        },
      ]),
    "reconnect_required",
  );
}
scenario(
  "signed signup",
  (v) =>
    (v.snapshot.mailingList = {
      signupUrl: "https://example.invalid/?to%6ben=no",
      submitUrl: "https://example.invalid/submit",
      consentText: "Updates",
      offers: [],
    }),
  "invalid_url",
);
async function original(request) {
  let plan;
  const { destinations } = request;
  const store = {
    getWebsite: async (w, id) => {
      assert.equal(w, actor.workspaceId);
      assert.equal(id, "site");
      return request.current;
    },
    getTarget: async (w, id) =>
      destinations.find((d) => d.target.id === id && d.target.workspaceId === w)
        ?.target,
    getConnection: async (w, id) =>
      destinations.find(
        (d) => d.connection?.id === id && d.connection.workspaceId === w,
      )?.connection,
    putPlan: async (row, source) => {
      assert.equal(source.assets[0].bytes.length, bytes.length);
      plan = JSON.parse(JSON.stringify(row));
    },
  };
  const websites = new WebsiteService({
    store,
    membership: async () => ({
      ...actor,
      userId: actor.actorId,
      status: "active",
      role: "owner",
    }),
    creatorIdentityAllowed: async () => true,
    capabilities: async () => request.limits,
    dependenciesEligible: async () => true,
    evaluateRelease: async () => ({
      decision: "allow",
      revision: request.policy,
      reasons: [],
    }),
    resolveSnapshot: async () => ({
      ...request.snapshot,
      assets: request.snapshot.assets.map((a) => ({ ...a, bytes })),
    }),
  });
  const publisher = new WebsitePublishingService({
    websites,
    store,
    adapters: [
      { id: "local", apiVersion: "2", validateTarget: async () => {} },
    ],
    authorize: async () => {},
    now: () => new Date(now),
  });
  try {
    const result = await publisher.review(
      actor,
      "site",
      1,
      destinations.map((d) => d.target.id),
      request.binding,
    );
    assert.equal(result.fingerprint, plan.fingerprint);
    return plan;
  } catch (e) {
    if (!e.code || e.code === "ERR_ASSERTION") throw e;
    assert.equal(plan, undefined);
    return { error: e.code };
  }
}
for (const c of cases) {
  c.expected = await original(c.request);
  assert.equal(c.expected.error, c.error, c.label);
  c.request.id = c.expected.id ?? "test-review";
}
const output = execFileSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/packages/website-drafts/Cargo.toml",
    "--example",
    "review",
  ],
  {
    encoding: "utf8",
    input: cases.map((c) => JSON.stringify(c.request)).join("\n") + "\n",
  },
)
  .trim()
  .split("\n")
  .map((s) => JSON.parse(s));
assert.equal(output.length, cases.length);
for (const [i, c] of cases.entries()) {
  assert.deepEqual(output[i], c.expected, c.label);
  assert.ok(!JSON.stringify(output[i]).includes("private-fixture"));
}
assert.equal(
  new Set(output.filter((x) => !x.error).map((x) => x.fingerprint)).size,
  8,
);
console.log(
  "Compared",
  cases.length,
  "website approval plans, exact fingerprints and refusals with the original publisher.",
);
