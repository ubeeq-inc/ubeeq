import { collectionCommerceContents } from "../../../../packages/commerce-runtime/dist/collectionCommerceContents.js";
// Two independent stores initialized through the public local adapter.
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
const mode = process.argv[2] ?? "static";
const dynamic = mode !== "static" && mode !== "history";
const asset = {
  objectId: "new-object",
  label: "Archive photo",
  byteLength: 123,
  checksum: "c".repeat(64),
  state: "available",
  contentType: "image/jpeg",
  publicPreview: false,
};
const prepared = {
  revision: "first",
  title: "Changed",
  description: "Updated",
  galleryIds: ["replacement"],
  collectionRoots: ["collection"],
  assets: [
    asset,
    mode === "invalid" ? { ...asset, publicPreview: true } : asset,
  ],
};
const restored = { ...prepared, revision: "second", galleryIds: ["gallery"] };
const dir = mkdtempSync(join(tmpdir(), "access-"));
const tokenKey = "local-fixture-key-for-commerce-tests";
const now = "2024-01-31T12:34:56.789Z";
const email = "verified@example.invalid";
const scope = {
  deploymentId: "tenant",
  ownerId: "creator",
  environment: "sandbox",
  createdAt: now,
  updatedAt: now,
};
const gallery = { type: "gallery", resourceId: "gallery" };
const role = {
  type: "discord_role",
  resourceId: "chat",
  guildId: "guild",
  roleId: "role",
};
const offer = {
  ...scope,
  id: "original",
  offerId: "logical",
  version: 1,
  title: "Archive",
  billing: "month",
  files: ["old"],
  benefits: [
    gallery,
    { type: "download", resourceId: "old" },
    { type: "package", resourceId: "archive" },
    role,
  ],
};
const current = {
  ...offer,
  id: "current",
  version: 2,
  files: ["file"],
  collectionRoots: ["collection"],
  benefits: [{ type: "gallery", resourceId: "new" }],
};
const catalogue = {
  roots: [
    {
      collectionId: "collection",
      title: "Images",
      revision: 2,
      volumeIds: ["volume"],
    },
    { collectionId: "second", title: "Second" },
  ],
  members: {
    collection: [
      { workId: "b", position: 2 },
      { workId: "a", position: 1 },
    ],
    second: [{ workId: "a", position: 0 }],
  },
  works: {
    a: {
      workId: "a",
      creatorId: "creator",
      revision: 3,
      title: "A",
      kind: "image",
    },
    b: {
      workId: "b",
      creatorId: "creator",
      revision: 4,
      title: "B",
      kind: "image",
    },
  },
  sources: {
    a: ["first", "next", "hidden"].map((assetId) => ({
      assetId,
      originalFilename: assetId + ".jpg",
      status: assetId === "hidden" ? "pending" : "ready",
      kind: "image",
      mimeType: "image/jpeg",
      storage: { bucket: "source", key: assetId },
    })),
    b: [
      {
        assetId: "last",
        status: "ready",
        kind: "image",
        mimeType: "image/png",
      },
    ],
  },
};
const writes = [];
const images = mode === "images" || mode === "versioned";
if (images) {
  delete offer.billing;
  delete current.billing;
  current.collectionRoots = ["collection", "second"];
  current.benefits = offer.benefits;
}
const prepareImages = collectionCommerceContents(
  {
    getCreatorById: async (id) => ({ id, status: "active" }),
    listCreatorCollections: async () => catalogue.roots,
    listCollectionWorks: async (_, id) => [...catalogue.members[id]],
    getWork: async (_, id) => catalogue.works[id],
    listCanonicalAssetsByWork: async (_, id) => catalogue.sources[id],
    readPublishingSource: async (a) => Buffer.from(a.assetId),
  },
  { tenantId: "tenant" },
  {
    put: async ({ object, body }) => {
      if (mode === "versioned") object.versionId = "opaque+/" + body.toString();
      writes.push([object, body.toString()]);
    },
  },
  async () => true,
  async () => true,
);
async function seed(file, run) {
  const store = new SqliteCommerceStore("tenant", file, tokenKey);
  let next = prepared;
  const service = new CommerceService({
    store,
    ...(dynamic
      ? {
          assertEligible: async (current) => {
            if (
              current.ownerId !== "creator" ||
              current.environment !== "sandbox"
            )
              throw Error("unexpected scope");
          },
          prepareCollectionContents:
            images ? prepareImages : async () => next,
        }
      : {}),
    tokenKey,
    publicBaseUrl: "http://localhost",
    now: () => new Date(now),
  });
  const member = await service.customerProfile("member");
  await store.transaction((tx) => {
    tx.put("customer", { ...member, verifiedEmails: [email] });
    for (const row of [
      offer,
      current,
      { ...current, id: "foreign", ownerId: "other", version: 4 },
      { ...current, id: "live", environment: "live", version: 5 },
      {
        ...current,
        id: "one-off",
        billing: undefined,
        version: dynamic ? 0 : 6,
      },
    ])
      tx.insert("offer", row);
    if (mode === "history") {
      const customerId = member.id;
      tx.insert("purchase", {...scope,id:"paid",customerId,paymentId:"pay",offerVersionId:"original",
        contentOfferVersionId:"current",state:"active",buyerEmail:"hidden@example.invalid"});
      tx.insert("payment",{...scope,id:"pay",checkoutId:"order",state:"complete"});
      tx.insert("checkout",{...scope,id:"order",customerId,billing:"month",subscriptionState:"ACTIVE"});
      tx.insert("package",{...scope,id:"archive",offerVersionId:"current",assetId:"file",state:"ready"});
      tx.insert("discordRole",{...scope,id:"assigned",customerId,guildId:"guild",roleId:"role"});
      tx.insert("job",{...scope,id:"retry",kind:"discord",referenceId:customerId,state:"failed",lastError:"timeout",leaseId:"hidden"});
      for (const guildId of ["guild","expired-guild"]) {
        tx.insert("guild",{...scope,id:guildId,guildId,inviteUrl:"https://example.invalid/"+guildId,roleIds:["role"]});
        tx.insert("entitlement",{...scope,id:"grant-"+guildId,purchaseId:"paid",customerId,
          benefit:{...role,guildId},assetIds:["file"],state:"active",startsAt:now,
          ...(guildId==="guild"?{}:{endsAt:now})});
      }
    }
    if (mode === "unclaimed") {
      tx.insert("purchase", {
        ...scope, id: "waiting", offerVersionId: "original", state: "active",
        buyerEmail: "waiting@example.invalid",
      });
      tx.insert("entitlement", {
        ...scope, id: "waiting-gallery", purchaseId: "waiting",
        state: "active", source: "payment", startsAt: now,
        assetIds: ["old"], benefit: gallery,
      });
    }
    if (dynamic) {
      for (const id of ["paid", "expired-paid", "cancelled"]) {
        tx.insert("purchase", {
          ...scope,
          id,
          customerId: member.id,
          state: id === "cancelled" ? "cancelled" : "active",
          offerVersionId: "original",
        });
        tx.insert("entitlement", {
          ...scope,
          id: "paid-" + id,
          purchaseId: id,
          customerId: member.id,
          state: "active",
          source: "payment",
          startsAt: now,
          endsAt: id === "expired-paid" ? now : "2024-03-01T00:00:00.000Z",
          assetIds: ["old"],
          benefit: gallery,
        });
      }
    }
    tx.insert("asset", {
      ...scope,
      id: "file",
      objectId: "private",
      source: { hidden: true },
      label: "File",
    });
    for (const [id, changes] of Object.entries({
      gift: {},
      unverified: { recipientEmail: "other@example.invalid" },
      revoked: { state: "revoked" },
      missing: { offerVersionId: "unknown" },
    })) {
      tx.insert("gift", {
        ...scope,
        id,
        state: "pending",
        recipientEmail: email,
        months: 1,
        offerVersionId: "original",
        ...changes,
      });
    }
    for (const [id, changes] of Object.entries({
      active: {},
      expired: { endsAt: now },
      future: { startsAt: "2024-02-01T00:00:00.000Z" },
      revoked: { state: "revoked" },
      other: { customerId: "other" },
    })) {
      tx.insert("entitlement", {
        ...scope,
        id,
        customerId: member.id,
        state: "active",
        startsAt: now,
        assetIds: [],
        benefit: gallery,
        ...changes,
      });
    }
  });
  if (!run) {
    store.close();
    return;
  }
  if (mode === "history") {
    const decorate = async row => ({...row,files:await store.transaction(tx =>
      (row.contentOffer ?? row.offer)?.files.map(id => ({id,label:tx.get("asset",id)?.label ?? "Unavailable file"})) ?? [])});
    const purchases = await Promise.all((await service.purchases("member")).map(decorate));
    const gifts = await Promise.all((await service.gifts("member")).map(decorate));
    store.close();
    return {history:{purchases,gifts}};
  }
  const access = await service.myAccess("member");
  if (mode === "restore") next = restored;
  const repeated = await service.myAccess("member");
  if (!dynamic) {
    await service.myAccess("first-visit");
    await service.attachAccountCustomer(
      "first-visit",
      "user",
      "New@Example.invalid",
    );
    await service.attachAccountCustomer(
      "first-visit",
      "user",
      "new@example.invalid",
    );
  }
  store.close();
  const db = new DatabaseSync(file);
  const rows = db
    .prepare("SELECT kind,payload FROM commerce_records ORDER BY kind,id")
    .all()
    .map(({ kind, payload }) => [kind, JSON.parse(payload)]);
  const unique = db
    .prepare("SELECT kind,key,record_id FROM commerce_uniques ORDER BY key")
    .all()
    .map(Object.values);
  db.close();
  return { access, repeated, rows, unique };
}
await seed(join(dir, "rust.sqlite"), false);
console.log(
  JSON.stringify({
    dir,
    catalogue,
    writes,
    prepared,
    restored,
    ...(await seed(join(dir, "node.sqlite"), true)),
  }),
);
