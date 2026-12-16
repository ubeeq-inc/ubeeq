// Invoke the real Node queue and a local in-memory relay for each case.
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { join } from "node:path";

const start = Date.parse("2026-03-14T10:20:30.000Z");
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
for (const name of [
  "active",
  "foreign",
  "absent",
  "withdrawn",
  "tie",
  "missing",
  "expired",
  "future",
  "busy",
  "retry",
  "latest-empty",
]) {
  const first = {
    ...scope,
    id: "1",
    supportEmail: "first@example.test",
    createdAt: date(-200),
    published: true,
  };
  const newest = {
    ...scope,
    id: "2",
    supportEmail: "current@example.test",
    createdAt: date(-100),
    published: name !== "withdrawn",
  };
  if (name === "tie") newest.createdAt = first.createdAt;
  if (name === "latest-empty") delete newest.supportEmail;
  const offers = [
    {
      ...newest,
      id: "3",
      ownerId: "unrelated",
      createdAt: date(0),
      supportEmail: "wrong@example.test",
    },
    {
      ...newest,
      id: "4",
      environment: "live",
      createdAt: date(1),
      supportEmail: "live@example.test",
    },
  ];
  if (name !== "absent" && name !== "foreign") offers.push(first);
  if (!["missing", "absent", "foreign"].includes(name)) offers.push(newest);
  if (name === "absent") offers.length = 0;
  const job = {
    ...scope,
    id: "alert",
    kind: "creator_notice",
    state: "pending",
    referenceId: "job-1",
    attempts: 0,
    dueAt: date(name === "future" ? 1 : 0),
  };
  if (name === "busy" || name === "expired")
    Object.assign(job, {
      state: "running",
      attempts: 1,
      leaseId: "previous",
      leaseUntil: date(name === "busy" ? 1 : 0),
    });
  if (name === "retry")
    Object.assign(job, {
      state: "failed",
      attempts: 3,
      lastError: "mail_delivery_unavailable",
    });
  const work = open(name + ".sqlite");
  const reference = open(name + "-reference.sqlite");
  for (const store of [work, reference])
    await store.transaction((tx) => {
      for (const offer of offers) tx.insert("offer", offer);
      tx.insert("job", job);
    });
  const messages = [];
  const service = new CommerceService({
    store: reference,
    now: () => new Date(start),
    tokenKey: "x".repeat(32),
    publicBaseUrl: "https://shop.example.test",
    mail: {
      send: async (message) => {
        messages.push(message);
      },
    },
  });
  const id = (await service.runNextJob("worker"))?.id ?? null;
  const jobs = await reference.transaction((tx) => tx.list("job"));
  result.push({ name, messages, jobs, id });
  work.close();
  reference.close();
}
console.log(JSON.stringify(result));
