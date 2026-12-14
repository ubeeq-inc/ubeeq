// Two independent stores initialized through the public local adapter.
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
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
async function seed(file, run) {
  const store = new SqliteCommerceStore("tenant", file, tokenKey);
  const service = new CommerceService({
    store,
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
      { ...current, id: "one-off", billing: undefined, version: 6 },
    ])
      tx.insert("offer", row);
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
  const access = await service.myAccess("member");
  await service.myAccess("member");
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
  return { access, rows, unique };
}
await seed(join(dir, "rust.sqlite"), false);
console.log(
  JSON.stringify({ dir, ...(await seed(join(dir, "node.sqlite"), true)) }),
);
