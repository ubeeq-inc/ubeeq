// Exercise the real Node queue, SQLite storage, scope lock and ZIP writer.
// Seed a second database for Rust before allowing either worker to run.
import { createHash } from "node:crypto";
import { join } from "node:path";
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import {
  commercePackageSize,
  streamCommerceZip,
} from "../../../../packages/commerce-runtime/dist/index.js";

const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const clock = Date.parse("2024-01-31T12:34:56.789Z");
const kinds = ["job", "asset", "package", "offer", "audit"];
const sources = {
  z: Buffer.from([0, 255, 1, 56, 13, 10]),
  a: Buffer.from("one\u0000two ★"),
  m: Buffer.from("an example with a longer name"),
};
const labels = {
  z: "../🎨.png",
  a: "sample // 01",
  m: "b".repeat(99) + "🎬 suffix",
};
const rows = [];
for (const mode of [
  "success",
  "live",
  "exact",
  "other-capacity",
  "withdrawn",
  "preview",
  "missing",
  "foreign",
  "other-environment",
  "short",
  "large",
  "corrupt",
  "quota",
  "format",
  "storage",
  "retry",
  "future",
  "busy",
  "expired",
  "missing-offer",
  "missing-package",
  "empty",
  "replay",
]) {
  const scope = {
    deploymentId: "tenant",
    ownerId: "writer",
    environment: mode === "live" ? "live" : "sandbox",
  };
  const files = mode === "empty" ? [] : Object.keys(sources);
  const offer = {
    ...scope,
    id: "version-1",
    files,
    title: "Volume 🎬",
    benefits: [{ type: "package", resourceId: "v" }],
  };
  const assets = files.map((id) => ({
    ...scope,
    id,
    label: labels[id],
    byteLength: sources[id].length,
    contentType: "image/png",
    checksum: digest(sources[id]),
    objectId: "private-" + id,
    state: "available",
    publicPreview: false,
  }));
  let limit = 1000000;
  if (["quota", "exact", "other-capacity"].includes(mode)) {
    limit =
      commercePackageSize(assets) +
      assets.reduce((n, a) => n + a.byteLength, 0) +
      10 -
      (mode === "quota" ? 1 : 0);
  }
  const first = assets[0];
  if (mode === "foreign") first.ownerId = "other";
  if (mode === "other-environment") first.environment = "live";
  if (mode === "withdrawn") first.state = "unavailable";
  if (mode === "preview") first.publicPreview = true;
  if (mode === "format") {
    first.byteLength = 0xffffffff;
    limit = 2 ** 35;
  }
  if (mode === "missing") assets.shift();
  let time = clock;
  let saved = null;
  const reads = [];
  const open = (file) =>
    new SqliteCommerceStore(
      "tenant",
      join(process.argv[2], file),
      "x".repeat(32),
    );
  const store = open(mode + "-node.sqlite");
  const other = open(mode + ".sqlite");
  const service = new CommerceService({
    store,
    now: () => new Date(time),
    tokenKey: "x".repeat(32),
    publicBaseUrl: "https://example.test",
    withStorageLock: (scope, op) =>
      store.withLock({ ...scope, environment: "live" }, op),
    assets: {
      async limitBytes(owner) {
        return (
          limit -
          (await store.transaction((tx) =>
            tx
              .list("asset")
              .filter((a) => a.ownerId === owner)
              .reduce((n, a) => n + a.byteLength, 0),
          ))
        );
      },
      async read(asset) {
        reads.push(asset.id);
        const data = sources[asset.id];
        if (asset.id === "a") {
          if (mode === "storage") throw new Error("not for the job record");
          if (mode === "short") return data.subarray(1);
          if (mode === "large") return Buffer.concat([data, data]);
          if (mode === "corrupt" || (mode === "retry" && time === clock))
            return Buffer.alloc(data.length);
        }
        return data;
      },
      async putPackageStream(job, id, assets, max) {
        const chunks = [];
        for await (const part of streamCommerceZip(
          assets,
          (asset) => service.ports.assets.read(asset),
          max,
        )) {
          chunks.push(part);
        }
        const body = Buffer.concat(chunks);
        saved = body.toString("base64");
        const checksum = digest(body);
        const object = {
          bucket: job.deploymentId,
          key: "cells/tenant/creators/writer/uploads/commerce-package-" + id,
          versionId: "stored-1",
          scope: "private",
          contentType: "application/zip",
          byteLength: body.length,
          checksum,
        };
        return {
          objectId: JSON.stringify(object),
          byteLength: body.length,
          checksum,
        };
      },
    },
  });
  for (const database of [store, other]) {
    await database.transaction((tx) => {
      if (mode !== "missing-offer") tx.insert("offer", offer);
      for (const asset of assets) tx.insert("asset", asset);
      tx.insert("asset", {
        ...scope,
        id: "other",
        byteLength: 10,
        state: "unavailable",
        ownerId: mode === "other-capacity" ? "other" : "writer",
        environment: "live",
      });
      service.ensureContentPackage(tx, offer);
      const job = tx.list("job")[0];
      if (mode === "future") job.dueAt = new Date(clock + 10).toISOString();
      if (["busy", "expired"].includes(mode)) {
        job.state = "running";
        job.attempts = 2;
        job.leaseId = "old";
        job.leaseUntil = new Date(
          mode === "busy" ? clock + 1 : clock,
        ).toISOString();
      }
      tx.put("job", job);
    });
  }
  if (mode === "missing-package") {
    // Simulate a historical orphan, without relying on a public delete API.
    for (const database of [store, other])
      database.db
        .prepare("DELETE FROM commerce_records WHERE kind='package'")
        .run();
  }
  const steps = [];
  const step = async () => {
    const job = await service.runNextJob("local");
    const records = await store.transaction((tx) =>
      Object.fromEntries(kinds.map((k) => [k, tx.list(k)])),
    );
    steps.push({
      time,
      job: job?.id ?? null,
      records,
      saved,
      reads: [...reads],
    });
  };
  await step();
  if (mode === "retry") {
    // Delivery of the separate mail notice is outside the package queue.
    await store.transaction((tx) => {
      const notice = tx.list("job").find((j) => j.kind === "creator_notice");
      notice.state = "done";
      tx.put("job", notice);
    });
    time += 1999;
    await step();
    time += 1;
    await step();
  }
  if (mode === "replay") {
    await store.transaction((tx) => {
      const job = tx.list("job")[0];
      job.state = "pending";
      tx.put("job", job);
    });
    time += 1000;
    await step();
    await step();
  }
  store.close();
  other.close();
  rows.push({ mode, limit, steps });
}
console.log(
  JSON.stringify({
    rows,
    sources: Object.fromEntries(
      Object.entries(sources).map(([k, v]) => [k, v.toString("base64")]),
    ),
  }),
);
