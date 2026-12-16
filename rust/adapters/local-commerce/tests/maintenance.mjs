// Compare the two transactional schedulers using independent encrypted stores.
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { join } from "node:path";

const start = Date.parse("2026-03-14T10:20:30.000Z");
const hour = 3600_000,
  day = 24 * hour;
const date = (delta) => new Date(start + delta).toISOString();
const scope = {
  deploymentId: "tenant",
  environment: "sandbox",
  ownerId: "publisher",
};
const result = [];
const open = (file) =>
  new SqliteCommerceStore(
    "tenant",
    join(process.argv[2], file),
    "x".repeat(32),
  );
const temporary = ["session", "login", "emailProof", "oauth", "claim"];
const tables = [
  "checkout",
  "payment",
  "job",
  "audit",
  "rate",
  "entitlement",
  "discordRole",
  "event",
  ...temporary,
];
for (const name of [
  "empty",
  "backlog",
  "expiry",
  "reconciliation",
  "roles",
  "batch",
]) {
  const work = open(name + ".sqlite");
  const reference = open(name + "-reference.sqlite");
  for (const store of [work, reference])
    await store.transaction((tx) => {
      const put = (kind, id, fields) =>
        tx.insert(kind, {
          ...scope,
          id,
          createdAt: date(-100),
          updatedAt: date(-100),
          ...fields,
        });
      if (name === "backlog") {
        const job = (id, age, fields = {}) =>
          put("job", id, {
            kind: "package",
            state: "pending",
            attempts: 0,
            dueAt: date(0),
            createdAt: date(-age),
            referenceId: id,
            ...fields,
          });
        job("outside", 900001);
        job("same-scope", hour, { state: "failed" });
        job("other-env", hour, {
          environment: "live",
          state: "running",
          leaseId: "leased",
          leaseUntil: date(hour),
        });
        job("other-owner", hour, { ownerId: "another" });
        job("boundary", 900000, { ownerId: "exact" });
        job("done", day, { state: "done", ownerId: "closed" });
      }
      if (name === "expiry") {
        for (const kind of temporary) {
          put(kind, "expired", { expiresAt: date(0) });
          put(kind, "live", { expiresAt: date(2 * day) });
          put(kind, "consumed", {
            expiresAt: date(hour),
            consumedAt: date(-1),
          });
        }
        for (const delta of [-day - 1, -day, 0])
          put("rate", "rate" + delta, {
            ownerId: "system",
            environment: "live",
            count: 1,
            windowAt: date(delta),
          });
        for (const delta of [0, 1, day])
          put("event", "ev" + delta, {
            eventId: "receipt" + delta,
            eventType: "received",
            verification: "verified",
            state: "processed",
            attempts: 1,
            payload: "synthetic",
            payloadExpiresAt: date(delta),
          });
        put("event", "stripped", { eventId: "receipt", state: "processed" });
        put("payment", "historical", {
          state: "completed",
          createdAt: date(-366 * day),
        });
        put("audit", "historical", {
          action: "settlement",
          createdAt: date(-366 * day),
        });
      }
      if (name === "reconciliation") {
        for (const state of ["pending", "creating", "completed", "cancelled"])
          put("checkout", state, { state });
        for (const subscriptionState of ["ACTIVE", "CANCELLED", "EXPIRED"])
          put("checkout", subscriptionState, {
            state: "completed",
            billing: { interval: "monthly" },
            subscriptionState,
          });
        for (const state of ["completed", "partially_refunded", "refunded"])
          put("payment", state, { state });
        for (const delta of [0, 1])
          put("payment", "edge" + delta, {
            state: "completed",
            createdAt: date(-30 * day + delta),
          });
      }
      if (name === "batch") {
        for (let i = 0; i < 101; ++i)
          put("checkout", "pending-" + String(i).padStart(3, "0"), {
            state: "pending",
          });
        put("payment", "paid", { state: "completed" });
      }
      if (name === "roles") {
        put("discordRole", "old", { customerId: "former" });
        for (const customerId of ["expired", "current", "another", "former"])
          put("entitlement", customerId, {
            customerId,
            benefit: { type: "discord_role" },
            state: "active",
            startsAt: date(-hour),
            endsAt: date(customerId === "expired" ? 0 : 2 * day),
          });
      }
    });
  let delta = 0;
  const service = new CommerceService({
    store: reference,
    now: () => new Date(start + delta),
    tokenKey: "x".repeat(32),
    publicBaseUrl: "https://shop.example.test",
  });
  const steps = [];
  for (delta of name === "batch" ? [0, 0, 0] : [0, 0, 1, hour - 1, hour, day]) {
    await service.schedule();
    const state = await reference.transaction((tx) =>
      Object.fromEntries(tables.map((kind) => [kind, tx.list(kind)])),
    );
    steps.push({ delta, state });
  }
  result.push({ name, steps });
  work.close();
  reference.close();
}
console.log(JSON.stringify(result));
