// Compare the Rust library directly to the built public core. This operates on
// synthetic records only. No file storage, provider or platform service is used.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  PUBLICATION_IMAGE_VARIANTS as variants,
  PublicationImageError,
  assertPublicationConfigurationRevision,
  comparePublicationImage,
  inheritedPublicationImageSelection as defaults,
  isPublicationIdentifier,
  publicationImageCanonicalJson,
  publicationImageFingerprint,
  resolvePublicationImageSelection,
  validatePublicationImageDeliveryEvidence,
  validatePublicationImageReviewSnapshot,
  validatePublicationImageSelection,
} from "../packages/core/dist/index.js";

const validateWatermark = (value) => {
  if (typeof value?.text !== "string" || value.text.length > 100) {
    throw new PublicationImageError(
      "invalid_request",
      "Invalid image selection.",
    );
  }
  return { text: value.text };
};
const resolve = (input) =>
  resolvePublicationImageSelection({ ...input, validateWatermark });
const operations = {
  validate: (v) => validatePublicationImageSelection(v, validateWatermark),
  resolve,
  identifier: isPublicationIdentifier,
  revision: (v) => {
    assertPublicationConfigurationRevision(v.configurationRevision);
    return v.configurationRevision ?? 0;
  },
  canonical: async (v) => ({
    json: publicationImageCanonicalJson(v),
    digest: await publicationImageFingerprint(v),
  }),
  compare: comparePublicationImage,
  review: (v) => {
    validatePublicationImageReviewSnapshot(v);
    return true;
  },
  delivery: (v) => {
    validatePublicationImageDeliveryEvidence(v);
    return true;
  },
};

const cases = [];
const check = (action, value) =>
  cases.push({ action, value: structuredClone(value) });
const owner = { tenantId: "tenant", creatorId: "creator" };
const binding = { ...owner, connectionId: "connection", destination: "site" };
const work = { ...owner, workId: "work", preferences: {} };
const publication = {
  ...binding,
  workId: work.workId,
  publicationId: "publication",
};
const collection = (id) => ({
  ...owner,
  collectionId: id,
  workIds: ["work"],
  revision: 27,
  preferences: { default: "share", watermark: { text: "Group" } },
});
const input = () => ({
  publication: { ...publication },
  work: structuredClone(work),
  connection: { ...binding },
  creator: {
    ...owner,
    revision: 3,
    preferences: {
      platforms: { site: "reduced" },
      watermark: { text: "Creator" },
    },
  },
  platform: { variant: "original", revision: 5, watermark: { text: "Shared" } },
  collections: [],
  variants: Object.fromEntries(
    variants.map((v) => [
      v,
      {
        enabled: true,
        available: true,
        width: 1800,
        height: 1200,
        recipeFingerprint: v,
        privateStorageKey: "must-never-appear",
      },
    ]),
  ),
});
const override = (value) => ({ mode: "override", value });
const context = (collectionId) => ({ mode: "collection", collectionId });
for (const value of [
  "",
  "id",
  "A\u0000B",
  "a\u007fb",
  "\ufeffid",
  "id\u00a0",
  "\u0085id",
  "🌿".repeat(100),
  "🌿".repeat(101),
  null,
  2,
]) {
  check("identifier", value);
  check("validate", { ...defaults(), context: context(value) });
}
for (const configurationRevision of [
  undefined,
  -1,
  null,
  0,
  1.1,
  Number.MAX_SAFE_INTEGER,
  Number.MAX_SAFE_INTEGER + 1,
  "0",
]) {
  check("revision", { configurationRevision });
  check("resolve", {
    ...input(),
    publication: { ...publication, configurationRevision },
  });
}
for (const v of [
  null,
  {},
  [],
  defaults(),
  { ...defaults(), schemaVersion: 0 },
  { ...defaults(), extra: true },
  { ...defaults(), context: { mode: "collection" } },
  { ...defaults(), watermark: { mode: "override" } },
  { ...defaults(), variant: { mode: "inherit", value: "original" } },
  { ...defaults(), variant: override("other") },
  { ...defaults(), watermark: override(null) },
  { ...defaults(), watermark: override({ text: "🌿".repeat(51) }) },
  { ...defaults(), watermark: override({ text: "印", remove: "unused" }) },
])
  check("validate", v);

for (const [row, keys] of Object.entries({
  publication: [...Object.keys(publication)],
  work: ["tenantId", "creatorId", "workId"],
  creator: Object.keys(owner),
  connection: Object.keys(binding),
})) {
  for (const key of keys) {
    const x = input();
    x[row][key] = row === "publication" ? " invalid" : "foreign";
    check("resolve", x);
  }
}

for (const variant of variants) {
  const x = input();
  x.publication.imageSelection = { ...defaults(), variant: override(variant) };
  check("validate", x.publication.imageSelection);
  for (const patch of [
    {},
    { enabled: false },
    { available: false },
    { recipeFingerprint: "" },
    { watermarkEnabled: true },
    { watermarkEnabled: false },
    { width: 0 },
    { width: null },
    { height: -1 },
    { width: undefined },
    { height: 1.2 },
    { width: 1e17 },
  ]) {
    const y = structuredClone(x);
    Object.assign(y.variants[variant], patch);
    check("resolve", y);
  }
  x.publication.imageSelection.watermark = override({
    text: "🖼",
    unused: true,
  });
  check("resolve", x);
  delete x.variants[variant];
  check("resolve", x);
}

const priorities = input();
priorities.work.preferences = {
  connections: { connection: "thumbnail" },
  platforms: { site: "original" },
  default: "reduced",
};
priorities.collections = [collection("album")];
const album = priorities.collections[0].preferences;
album.connections = { connection: "original" };
album.platforms = { site: "share-alternate" };
const personal = priorities.creator.preferences;
personal.connections = { connection: "watermarked-original" };
personal.default = "thumbnail";
const workPrefs = priorities.work.preferences;
for (const [p, name] of [
  [workPrefs, "connections"],
  [workPrefs, "default"],
  [album, "connections"],
  [album, "platforms"],
  [album, "default"],
  [personal, "connections"],
  [personal, "platforms"],
  [personal, "default"],
  [album, "watermark"],
  [personal, "watermark"],
  [priorities.platform, "watermark"],
]) {
  check("resolve", priorities);
  delete p[name];
}
check("resolve", priorities);

for (const collections of [
  [],
  [collection("one")],
  [collection("one"), collection("two")],
  [{ ...collection("one"), creatorId: "wrong" }, collection("two")],
  [{ ...collection("one"), tenantId: "wrong" }],
  [{ ...collection("one"), workIds: ["foreign"] }],
]) {
  const data = { ...input(), collections };
  check("resolve", data);
  data.work.defaultsCollectionId = "two";
  check("resolve", data);
  data.publication.imageSelection = { ...defaults(), context: context("one") };
  check("resolve", data);
  data.requestedCollectionId = "two";
  check("resolve", data);
  data.publication.unresolvedImageContext = { sourceCollectionId: "one" };
  delete data.requestedCollectionId;
  data.variants = {};
  check("resolve", data);
}
for (const row of ["work", "creator", "platform"]) {
  const data = input();
  data[row].revision = -1;
  check("resolve", data);
  data.work.preferences.default = "share";
  check("resolve", data);
  data.creator.preferences = {};
  delete data.work.preferences.default;
  check("resolve", data);
}
for (const v of [
  {},
  [null, false, true, 'a\n\t"🧩', {}],
  {
    b: 0,
    a: [
      -0,
      1e-8,
      1.09e-6,
      1e20,
      1e21,
      1.2345678901234567,
      Number.MIN_VALUE,
      Number.MAX_VALUE,
    ],
  },
  {
    2: true,
    10: false,
    "01": [],
    4294967295: "a",
    4294967294: "b",
    "🌿": "c",
    "\ue000": "d",
  },
  JSON.parse('{"__proto__":"value","constructor":123}'),
])
  check("canonical", v);

const checksum = "a".repeat(64),
  alternate = "b".repeat(64);
const resolution = await resolve(input());
const confirmed = {
  sourceAssetId: "asset",
  sourceChecksum: checksum,
  recipeFingerprint: checksum,
  imageFingerprint: resolution.imageFingerprint,
  width: 1800,
  height: 1200,
  sizeBytes: 7600,
  variant: "reduced",
  confirmedAt: "2025-04-23T05:00:24.100+02:00",
  operationId: "operation",
  fileChecksum: checksum,
  mimeType: "image/png",
};
for (const patch of [
  {},
  { watermarkFingerprint: checksum },
  { watermarkFingerprint: null },
  { confirmedAt: "not-a-date" },
  { confirmedAt: "2025-02-31" },
  { confirmedAt: "2025-01-01T15:61:01Z" },
  { confirmedAt: 0 },
  { confirmedAt: false },
  { sourceAssetId: "" },
  { fileChecksum: checksum.toUpperCase() },
  { mimeType: "image/svg+xml" },
  { mimeType: "image/jpeg;charset=x" },
  { variant: "other" },
  { recipeFingerprint: "abc" },
  { width: 0 },
  { sizeBytes: 0.1 },
]) {
  check("delivery", { ...confirmed, ...patch });
}
const desired = {
  resolution,
  sourceAssetId: "asset",
  sourceChecksum: checksum,
  recipeFingerprint: checksum,
};
for (const patch of [
  {},
  { confirmed: null },
  { confirmed },
  { confirmed: { ...confirmed, width: 50 } },
  { confirmed: { ...confirmed, variant: "original" } },
  { confirmed, sourceChecksum: alternate, watermarkFingerprint: alternate },
  {
    confirmed: {
      ...confirmed,
      variant: "original",
      sourceAssetId: "other",
      watermarkFingerprint: alternate,
      recipeFingerprint: alternate,
    },
  },
  {
    confirmed,
    resolution: {
      ...resolution,
      blockers: ["publication_context_unavailable"],
    },
  },
]) {
  const current = { ...desired, ...patch };
  check("compare", current);
  const reviewed = await comparePublicationImage(current);
  check("compare", {
    ...current,
    acceptedDifferenceFingerprint: reviewed.fingerprint,
  });
  check("compare", {
    ...current,
    acceptedDifferenceFingerprint: reviewed.fingerprint,
    sourceAssetId: "changed",
  });
}

const review = {
  schemaVersion: 1,
  publicationId: "p",
  workId: "w",
  connectionId: "connection",
  configurationRevision: 0,
  workRevision: 1,
  account: { providerNamespace: "site", remoteAccountId: "account" },
  metadata: {},
  metadataFingerprint: checksum,
  dependencyFingerprint: checksum,
  imageFingerprint: checksum,
  source: { assetId: "asset", checksum },
  file: {
    fileReference: "review-file",
    checksum,
    sizeBytes: 800,
    mimeType: "image/webp",
    width: 500,
    height: 320,
  },
  variant: "share",
  imageChoice: "saved",
  recipeFingerprint: checksum,
  targets: [{ id: "album", access: "private" }],
  desiredStatus: "draft",
};
const remoteBinding = {
  providerNamespace: "site",
  objectType: "draft",
  ownershipBoundary: "namespace",
  remoteId: "object",
};
const remoteTransition = { kind: "publish-draft", resultObjectType: "post" };
for (const key of Object.keys(review)) {
  const incomplete = { ...review };
  delete incomplete[key];
  check("review", incomplete);
}
for (const change of [
  {},
  { configurationRevision: null },
  { workRevision: 0 },
  { metadata: [] },
  { watermarkFingerprint: null },
  { collectionId: " " },
  { imageChoice: "operation", desiredStatus: "scheduled" },
  { remoteBinding },
  { remoteBinding: null },
  { remoteBinding: { ...remoteBinding, providerNamespace: "other" } },
  { remoteBinding: { ...remoteBinding, remoteId: "pending:1" } },
  { remoteTransition },
  { remoteBinding, remoteTransition },
  { remoteBinding, remoteTransition, desiredStatus: "live" },
  {
    remoteBinding,
    remoteTransition: { ...remoteTransition, resultObjectType: "draft" },
    desiredStatus: "live",
  },
  { targets: [...review.targets, ...review.targets] },
  ...[100, 101].map((length) => ({
    targets: Array.from({ length }, (_, i) => ({
      id: String(i),
      access: "private",
    })),
  })),
  { file: { ...review.file, fileReference: "" } },
  { file: { ...review.file, width: 1.2 } },
])
  check("review", { ...review, ...change });

const actual = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/publication-images/Cargo.toml",
      "--example",
      "parity",
    ],
    {
      cwd: fileURLToPath(new URL("../", import.meta.url)),
      input: JSON.stringify(cases),
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
    },
  ),
);
assert.equal(actual.length, cases.length);
const totals = {};
for (const [i, { action, value }] of cases.entries()) {
  let expected;
  try {
    expected = { value: await operations[action](value) };
  } catch (error) {
    if (!(error instanceof PublicationImageError)) throw error;
    expected = { error: error.code, message: error.message };
  }
  assert.deepEqual(actual[i], expected, action + " case " + i);
  assert.ok(!JSON.stringify(actual[i]).includes("must-never-appear"));
  totals[action] = (totals[action] ?? 0) + 1;
}
console.log(
  "Compared " +
    cases.length +
    " publication image cases against the public core.",
  totals,
);
