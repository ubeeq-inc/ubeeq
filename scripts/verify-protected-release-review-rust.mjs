// Premium review keeps the approved preview public and the full output
// private. Use the existing coordinator as a read-only comparison source.
import assert from "node:assert/strict";
import { publicationIdentityHash } from "@ubeeq/persistence";

const id = "version-1";
const key = "commerce:" + id;
const clone = structuredClone;
const defaults = {
  amount: "24.05",
  currency: "USD",
  supportEmail: "support@example.invalid",
  terms: "Personal use",
  kind: "purchase",
  downloads: true,
  packageDownload: false,
  futureAdditions: "included",
};
export function protect(v, stored, grouping) {
  stored(v);
  grouping(v);
  v.d.settings.access = "premium";
  v.d.settings.offerId = key;
  v.d.settings.commerceOffer = { id, environment: "sandbox" };
  v.d.settings.commerce = clone(defaults);
  v.d.previews[0].previewCollectionId = "gallery";
  v.collection.gallery = {
    ...v.scope,
    collectionId: "gallery",
    slug: "sample",
    status: "draft",
    type: "gallery",
    revision: 2,
    category: "free_preview",
    relationships: {
      premiumCollectionIds: ["volume"],
      relatedCollectionIds: [],
    },
  };
  v.d.units.push({ kind: "collection", id: "gallery", revision: 2 });
  const offer = {
    id,
    ownerId: v.d.creatorId,
    offerId: "base",
    deploymentId: "demo",
    environment: "sandbox",
    version: 1,
    published: true,
    connectionId: "connection",
    merchantId: "merchant",
    currency: "USD",
    amountMinor: 2405,
    terms: defaults.terms,
    supportEmail: defaults.supportEmail,
    benefits: [
      { type: "gallery", resourceId: "volume" },
      { type: "download", resourceId: "book" },
    ],
  };
  v.offers = {
    [key]: {
      creatorId: v.d.creatorId,
      id,
      status: "published",
      visibility: "premium",
      snapshot: {
        offer,
        connection: { id: "connection", merchantId: "merchant" },
      },
    },
  };
  return offer;
}

export function offerOracle(v) {
  return {
    validateNativeCollectionOffer: async (creator, audience, chosen) => {
      assert.equal(creator, v.d.creatorId);
      assert.equal(audience, "premium");
      assert.equal(chosen, v.d.settings.offerId);
    },
    resolvedContentOffer: async (creator, chosen) => {
      assert.equal(creator, v.d.creatorId);
      assert.equal(chosen, v.d.settings.offerId);
      return clone(v.offers[chosen]);
    },
  };
}

export function checkOffer(v, body, release) {
  const offer = v.offers[v.d.settings.offerId];
  assert.equal(release.offerFingerprint, publicationIdentityHash(offer));
  assert.equal(release.outputs.length, 1);
  assert.equal(release.fullOutputs.length, 1);
  assert.equal(release.fullOutputs[0].kind, "full");
  assert.equal(release.outputs[0].kind, "preview");
  assert.notDeepEqual(release.outputs[0].body, release.fullOutputs[0].body);
  assert.deepEqual(body.release.outputs[0].body, release.outputs[0].body);
  assert.doesNotMatch(
    JSON.stringify(body.release),
    /offerFingerprint|merchantId|connectionId|fullOutputs|snapshot/,
  );
}

export async function compareProtected({
  example,
  grouping,
  stored,
  check,
  failure,
  unavailable,
  schedule,
  targets,
}) {
  const configure = (v) => protect(v, stored, grouping);
  const good = await example(
    "protected preview and private full output",
    configure,
  );
  await example("protected full destination still reviews the preview", (v) => {
    configure(v);
    v.d.settings.publishDestinations[0].representation = "full";
  });
  await example("protected recurring release and package", (v) => {
    const offer = configure(v);
    offer.billing = "year";
    offer.benefits.push({ type: "package", resourceId: "book" });
    Object.assign(v.d.settings.commerce, {
      billing: "year",
      kind: "subscription",
      packageDownload: true,
    });
    v.actionName = "schedule";
    v.d.settings.releaseTime = schedule;
  });
  await example("protected local currency without fractions", (v) => {
    Object.assign(configure(v), { currency: "JPY", amountMinor: 1200 });
    Object.assign(v.d.settings.commerce, { amount: "1200", currency: "JPY" });
  });
  await example("protected without proposed terms", (v) => {
    configure(v);
    delete v.d.settings.commerce;
  });
  await example("protected gallery announcement", (v) => {
    configure(v);
    targets(v);
  });
  await example("published legacy grouping", (v) => {
    configure(v);
    delete v.d.settings.commerceOffer;
    delete v.d.settings.commerce;
    v.d.settings.offerId = "bound";
    v.offers = {
      bound: {
        groupingId: "bound",
        creatorId: v.d.creatorId,
        visibility: "premium",
        status: "published",
      },
    };
  });
  await example(
    "protected unavailable offer",
    (v) => {
      configure(v);
      delete v.offers[key];
    },
    "offering_unavailable",
  );
  await example(
    "protected draft offer",
    (v) => {
      configure(v);
      v.offers[key].status = "draft";
    },
    "offering_unavailable",
  );
  await example(
    "protected snapshot missing",
    (v) => {
      configure(v);
      delete v.offers[key].snapshot;
    },
    "offering_unavailable",
  );
  await example(
    "preview benefit cannot grant the protected collection",
    (v) => {
      configure(v).benefits[0].resourceId = "gallery";
    },
    "offering_scope_mismatch",
  );
  for (const [label, alter] of [
    ["currency", (o) => (o.currency = "CAD")],
    ["amount", (o) => o.amountMinor++],
    ["licence", (o) => (o.terms = "Changed terms")],
    ["support", (o) => (o.supportEmail = "other@example.invalid")],
    ["billing", (o) => (o.billing = "month")],
    ["download", (o) => o.benefits.pop()],
    [
      "package",
      (o) => o.benefits.push({ type: "package", resourceId: "book" }),
    ],
  ])
    await example(
      "protected changed " + label,
      (v) => alter(configure(v)),
      "offering_terms_changed",
    );

  const unbound = failure(
    409,
    "offering_unavailable",
    "Publish the configured premium gallery offer before releasing its protected contents.",
  );
  for (const [label, alter, expected = unbound] of [
    ["host offline", (_, s) => (s.offersOffline = true), unavailable],
    ["other version ID", (o) => (o.snapshot.offer.id = "other-version")],
    ["missing version", (o) => delete o.snapshot.offer.version],
    ["non-premium", (o) => (o.visibility = "private")],
    [
      "inactive gallery",
      (_, s) => (s.collection.gallery.status = "unavailable"),
      unavailable,
    ],
    [
      "unprotected gallery",
      (_, s) => (s.collection.gallery.category = "premium"),
      unavailable,
    ],
    ["substituted version", (o) => (o.id = "other")],
    ["different creator", (o) => (o.creatorId = "other")],
    ["different tenant", (o) => (o.tenantId = "other")],
    ["different cell", (o) => (o.snapshot.cellId = "other")],
    ["other owner", (o) => (o.snapshot.offer.ownerId = "other")],
    ["withdrawn", (o) => (o.snapshot.offer.published = false)],
    ["deleted", (o) => (o.deletion = { requestedAt: "now" })],
    ["different environment", (o) => (o.snapshot.offer.environment = "live")],
    ["different connection", (o) => (o.snapshot.connection.id = "other")],
    ["different merchant", (o) => (o.snapshot.connection.merchantId = "other")],
    [
      "wrong preview relationship",
      (_, s) =>
        (s.collection.gallery.relationships.premiumCollectionIds = ["other"]),
      unavailable,
    ],
  ]) {
    const s = clone(good);
    alter(s.offers[key], s);
    check("protected guard " + label, s, expected);
  }
}
