// Original service and command processor as behavioral oracles. Use
// synthetic adapter observations only. No publishing or storage is wired.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import {
  collectionMetadata as api,
  collectionMetadataCommands as commands,
  collectionMetadataService as services,
} from "@ubeeq/core";

const now = () => "2026-05-01T13:30:00.000Z";
const cwd = fileURLToPath(new URL("../", import.meta.url));
const sha256Hex = (v) => createHash("sha256").update(v).digest("hex");
const normalize = (x) => JSON.parse(JSON.stringify(x));
const local = {
  tenantId: "space",
  creatorId: "author",
  collectionId: "collection",
  revision: 4,
  title: "Story",
  description: "First paragraph",
  status: "draft",
  updatedAt: now(),
};
const fields = ["title", "description", "cover"];
const offer = { readable: true, writable: true, clearable: true };
const full = {
  revision: "stable",
  fields: Object.fromEntries(fields.map((f) => [f, offer])),
  automatic: true,
  freshnessMs: 1000,
  conditionalWrite: true,
  emptyCreation: false,
};
const endpoint = (identity, kind = "platform") => ({
  identity,
  kind,
  platform: "blog",
  remoteCollectionId: identity,
  title: "Remote " + identity,
});
const blog = endpoint("blog"),
  page = endpoint("page", "native-publication"),
  other = endpoint("other");
const normal = api.nativeMetadata(local),
  changed = { ...normal, title: "Outside", description: "Hello <crew>\n& all" };
const observed = (values, capabilities = full) => ({
  fields: api.cellsFromValues(values),
  capabilities,
  version: "v1",
});
const host = {
  endpoints: [blog, page, other],
  remote: {
    blog: observed(changed),
    page: observed(normal),
    other: observed(changed),
  },
};
const base = {
  collection: local,
  state: api.emptyMetadataState(),
  graph: api.emptyMetadataGraph(),
  host,
  actor: "editor",
};
const link = (ep, role = "RELATED", settings = {}) => ({
  id: "id-" + ep.identity,
  endpoint: ep,
  role,
  revision: 1,
  lifecycle: "ACTIVE",
  fields: role === "RELATED" ? [] : fields,
  ...(role === "RELATED" ? {} : { policy: "APPROVAL_REQUIRED" }),
  overrides: {},
  baseline: {},
  rejected: {},
  actorId: "owner",
  createdAt: now(),
  activated: false,
  ...settings,
});
const ready = (...connections) => ({
  ...base,
  state: {
    ...api.emptyMetadataState(),
    initialized: true,
    legacyMigrated: true,
    connections,
  },
});
const one = ready(link(blog));
const incoming = ready(link(blog, "SOURCE", { activated: true }));
const published = ready(link(page, "DESTINATION", { activated: true }));
const cases = [],
  expected = [];
async function oracle(input) {
  const {
    collection: c,
    state,
    graph,
    host: h,
    actor,
    operation,
    body,
  } = structuredClone(input);
  let serial = 0,
    reads = 0;
  const createId = () => "fixed-" + h.case + "-" + ++serial;
  const domain = api.createMetadataDomain({ sha256Hex, createId, now });
  const actors = new Set();
  const allowed = (who) => who === "editor" || (who === "owner" && !h.revoked);
  const ports = {
    domain,
    createId,
    now,
    enabled: () => h.enabled !== false,
    tenantId: () => "space",
    getGraph: async () => graph,
    recordAuthorization: (_, id) => actors.add(id),
    // Rust carries every positive permission check into the conditional
    // commit, even if the subsequent adapter read fails. The original
    // processor records only the actor on successful application.
    canManage: async (_, creator, id) => {
      if (allowed(id)) actors.add(id);
      return allowed(id);
    },
    endpoints: async () => h.endpoints,
    authorize: async (_, collection, who) => {
      if (!allowed(who))
        api.metadataError(
          "permission_denied",
          "Collection management permission is required.",
        );
    },
    legacyRelationships: async () => ({
      endpoints: h.legacy ?? [],
      publications: (h.publications ?? []).map((destination) => ({
        destination,
      })),
    }),
    publicationIdentity: (t, c, d) => "native:" + t + ":" + c + ":" + d,
    validateDestination: async (_, c, conn) => {
      if (h.rejectDestination || conn.endpoint.kind !== "native-publication")
        api.metadataError("permission_denied", "Destination unavailable.");
    },
    adapter: async (_, c, s, who, ep) => ({
      capabilities: () => h.remote[ep.identity].capabilities,
      readCollectionMetadata: async () => {
        reads++;
        if (h.rejectRead === reads || h.rejectEndpoint === ep.identity)
          api.metadataError("unavailable_value", "Read unavailable.");
        const data = h.remote[ep.identity];
        return domain.metadataSnapshot(ep.identity, data.fields, data.version);
      },
    }),
  };
  const service = services.createMetadataService(ports);
  const run = commands.createMetadataCommandProcessor({ ...ports, service });
  try {
    const out = await run.execute({}, c, state, actor, operation, body);
    return normalize({
      state,
      collection: out.collection ?? null,
      graph: out.graph ?? null,
      expectedGraphRevision: out.expectedGraphRevision ?? null,
      resultId: out.resultId ?? null,
      actors: [...actors].sort(),
      reads,
    });
  } catch (e) {
    if (!(e instanceof api.CollectionMetadataError)) throw e;
    return { failure: { code: e.code, message: e.message }, reads };
  }
}
async function add(setup, operation, body = {}, options = {}) {
  const data = normalize({
    ...setup,
    operation,
    body,
    host: { ...setup.host, ...options, case: cases.length },
  });
  const result = await oracle(data);
  cases.push(data);
  expected.push(result);
  return result;
}
function advance(setup, result) {
  assert.ok(!result.failure, JSON.stringify(result.failure));
  return {
    ...setup,
    state: result.state,
    collection: result.collection ?? setup.collection,
    graph: result.graph ?? setup.graph,
  };
}
const select = (connectionId = "id-blog", more = {}) => ({
  connectionId,
  ...more,
});
const configure = (role = "SOURCE", extra = {}) =>
  select("id-blog", { fields: ["title", "description"], role, ...extra });
const review = (p, extra = {}) => ({ proposalId: p.resultId, ...extra });

await add(
  base,
  "initialize",
  {},
  { legacy: [blog, page, blog], publications: ["blog", "web"] },
);
const first = await add(base, "relate", { endpointIdentity: "blog" });
await add(advance(base, first), "relate", { endpointIdentity: "blog" });
await add(base, "relate", { endpointIdentity: "outside" });
await add(base, "relate", { endpointIdentity: "blog" }, { rejectRead: 1 });
for (const operation of [
  "initialize",
  "relate",
  "configure-preview",
  "propose",
  "copy-preview",
  "reject",
  "apply",
  "refresh",
  "pause",
  "detach",
  "resume",
  "unknown",
]) {
  await add(base, operation);
  await add({ ...base, actor: "viewer" }, operation);
  await add(base, operation, {}, { enabled: false });
  for (const status of ["archived", "deleted"])
    await add({ ...base, collection: { ...local, status } }, operation);
}
for (const setup of [
  one,
  incoming,
  published,
  ready(link(blog, "SOURCE", { lifecycle: "PAUSED" })),
]) {
  const connection = setup.state.connections[0];
  for (const operation of [
    "refresh",
    "pause",
    "detach",
    "resume",
    "propose",
    "copy-preview",
  ]) {
    const body = select(connection.id, { fields: ["title"] });
    await add(setup, operation, body);
    if (!["pause", "detach"].includes(operation))
      await add(setup, operation, body, { rejectRead: 1 });
  }
}
for (const input of [
  configure("WRONG"),
  configure("SOURCE", { fields: [] }),
  configure("SOURCE", { policy: "unexpected" }),
  configure("SOURCE", { overrides: { title: "blocked" } }),
  configure("DESTINATION", { overrides: { cover: null } }),
  configure("DESTINATION", { overrides: { membership: true } }),
  configure("DESTINATION", { fields: ["wrong"] }),
])
  await add(one, "configure-preview", input);
await add(
  ready(link(blog), link(other, "SOURCE")),
  "configure-preview",
  configure(),
);
await add(ready(link(page)), "configure-preview", {
  ...configure(),
  connectionId: "id-page",
});
await add(
  one,
  "configure-preview",
  configure("SOURCE", { policy: "AUTOMATIC" }),
  {
    remote: {
      blog: observed(changed, {
        ...full,
        automatic: false,
        reason: "Manual only.",
      }),
    },
  },
);
for (const disabled of ["readable", "writable"]) {
  await add(one, "configure-preview", configure("DESTINATION"), {
    remote: {
      blog: observed(changed, {
        ...full,
        fields: { ...full.fields, title: { ...offer, [disabled]: false } },
      }),
    },
  });
}
// Stopping metadata management must not require remote permission.
for (const setup of [
  incoming,
  ready(link(blog, "SOURCE", { lifecycle: "PAUSED" })),
]) {
  const p = await add(
    setup,
    "configure-preview",
    configure("RELATED", { fields: [] }),
    { rejectRead: 1 },
  );
  assert.equal(p.reads, 0);
  const saved = await add(advance(setup, p), "apply", review(p), {
    rejectRead: 1,
  });
  assert.equal(saved.reads, 0);
  assert.equal(saved.state.connections[0].activated, false);
}
// Compare draft and explicitly reviewed configurations, including partial
// approval and resumptions against the new local revision.
for (const policy of ["ON_REQUEST", "AUTOMATIC", "APPROVAL_REQUIRED"]) {
  for (const kind of ["SOURCE", "DESTINATION"]) {
    const target = kind === "SOURCE" ? blog : page;
    const options =
      kind === "SOURCE"
        ? {}
        : { overrides: { title: "Override", description: "Different" } };
    const setup = ready(link(target));
    const body = select("id-" + target.identity, {
      role: kind,
      fields: ["title", "description"],
      policy,
      ...options,
    });
    const p = await add(setup, "configure-preview", body);
    const pending = advance(setup, p);
    const duplicate = await add(pending, "configure-preview", body);
    assert.equal(duplicate.resultId, p.resultId);
    await add(pending, "apply", review(p));
    await add(pending, "apply", review(p, { activate: true }));
    await add(
      pending,
      "apply",
      review(p, { applyInitial: true, activate: true }),
      { rejectDestination: true },
    );
    const apply = await add(
      pending,
      "apply",
      review(p, { applyInitial: true, activate: true }),
    );
    const active = advance(pending, apply);
    await add(active, "apply", review(p));
    await add(active, "refresh", select(body.connectionId));
    await add(active, "pause", select(body.connectionId));
    await add(active, "detach", select(body.connectionId));
    const part = await add(
      pending,
      "apply",
      review(p, { fields: ["title"], applyInitial: true }),
    );
    const half = advance(pending, part);
    await add(
      half,
      "apply",
      review(p, { fields: ["description"], activate: true }),
    );
    await add(half, "reject", review(p));
    await add(half, "apply", review(p, { fields: ["cover"] }));
    await add(pending, "reject", review(p));
  }
}
const request = await add(incoming, "propose", select());
const pending = advance(incoming, request);
const reject = await add(pending, "reject", review(request));
const declined = advance(pending, reject);
await add(declined, "propose", select());
await add(declined, "propose", select(undefined, { reviewAgain: true }));
await add(declined, "reject", review(request));
await add(pending, "apply", review(request), { rejectRead: 1 });
await add(pending, "apply", review(request), {
  remote: { blog: observed({ ...changed, title: "Edited again" }) },
});
await add(pending, "apply", review(request), {
  remote: { blog: observed(changed, { ...full, revision: "new" }) },
});
await add(
  { ...pending, collection: { ...local, title: "Edited locally" } },
  "apply",
  review(request),
);
await add(
  { ...pending, collection: { ...local, metadataRevision: 2 } },
  "apply",
  review(request),
);
const revised = structuredClone(pending);
revised.state.connections[0].revision++;
await add(revised, "apply", review(request));
await add(pending, "refresh", select(), {
  remote: { blog: observed({ ...changed, title: "Changed again" }) },
});
await add(pending, "refresh", select(), { rejectRead: 1 });
await add(pending, "apply", review(request, { fields: ["cover"] }));
await add(pending, "apply", review(request, { fields: [] }));
const copy = await add(
  one,
  "copy-preview",
  select(undefined, { fields: ["title", "description"] }),
);
await add(advance(one, copy), "apply", review(copy));
await add(
  ready(link(blog), link(other, "SOURCE")),
  "copy-preview",
  select(undefined, { fields: ["description"] }),
);
await add(
  ready(link(blog, "SOURCE", { fields: ["title"] })),
  "propose",
  select(undefined, { fields: ["description"] }),
);
const hash = api.createMetadataDomain({
  sha256Hex,
  createId: () => "prior",
  now,
}).fieldHash;
const baseline = (values) =>
  Object.fromEntries(
    fields.map((f) => [
      f,
      { snapshotId: "prior", hash: hash(f, values[f]), value: values[f] },
    ]),
  );
for (const options of [
  {},
  { revoked: true },
  { rejectRead: 2 },
  { rejectDestination: true },
]) {
  const src = link(blog, "SOURCE", {
    policy: "AUTOMATIC",
    activated: true,
    baseline: baseline(normal),
  });
  const dest = link(page, "DESTINATION", {
    policy: "AUTOMATIC",
    activated: true,
    baseline: baseline(normal),
  });
  await add(ready(src), "refresh", select(), options);
  await add(ready(src, dest), "refresh", select(), options);
  const setup = ready(link(blog), dest);
  const p = await add(
    setup,
    "copy-preview",
    select(undefined, { fields: ["title"] }),
  );
  await add(advance(setup, p), "apply", review(p), options);
}
for (const cover of [
  { kind: "asset", assetId: "other" },
  { kind: "remote", identity: "image", url: "https://example.invalid/image" },
  null,
]) {
  const options = { remote: { blog: observed({ ...normal, cover }) } };
  const p = await add(
    one,
    "copy-preview",
    select(undefined, { fields: ["cover"] }),
    options,
  );
  await add(advance(one, p), "apply", review(p), options);
}
export { cases, expected };
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = JSON.parse(
    execFileSync(
      "cargo",
      [
        "run",
        "--offline",
        "--locked",
        "--quiet",
        "--manifest-path",
        "rust/packages/collection-metadata/Cargo.toml",
        "--example",
        "commands",
      ],
      {
        cwd,
        input: JSON.stringify(cases),
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
      },
    ),
  );
  assert.equal(out.length, cases.length);
  for (const [index, actual] of out.entries()) {
    const input = cases[index];
    try {
      assert.deepEqual(actual, expected[index]);
    } catch (e) {
      console.error(
        "Mismatch in case " +
          index +
          " " +
          input.operation +
          " " +
          JSON.stringify(input.body),
      );
      throw e;
    }
  }
  console.log(
    "Matched " +
      cases.length +
      " collection commands, " +
      expected.filter((v) => v.failure).length +
      " rejected, " +
      cases.filter((c) => c.operation === "apply").length +
      " apply attempts and " +
      expected.reduce((n, v) => n + v.reads, 0) +
      " adapter reads.",
  );
}
