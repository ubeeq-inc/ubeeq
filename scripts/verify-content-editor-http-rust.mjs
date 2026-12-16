// Drive the real Node adapter with local request streams. No HTTP server,
// user session or object storage is required.
import assert from "node:assert/strict";
import { Readable } from "node:stream";
import { createContentPreparationNodeHandler } from "../packages/runtime/dist/content-preparation-node.js";

const copy = (value) => JSON.parse(JSON.stringify(value));
export async function compareHttp({ fixture, check, recordCommand }) {
  const f = fixture(),
    { atomic, service } = f;
  const writes = recordCommand(service, atomic);
  const state = () => {
    const data = {
      action: "http",
      active: true,
      editor: true,
      manager: true,
      home: "cell",
      defaults: f.host.defaultSettings(),
      work: Object.fromEntries(f.works.map((w) => [w.workId, w])),
      draft: {},
      operation: {},
      receipt: {},
      presets: [],
      versions: [],
      context: { collections: [] },
    };
    for (const [k, v] of f.rows) {
      const [type, id] = JSON.parse(k);
      for (const kind of ["draft", "operation", "receipt"])
        if (type === service.kind("creator", kind)) data[kind][id] = v;
      if (type === service.kind("creator", "preset")) data.presets.push(v);
      if (type === service.kind("creator", "preset-version"))
        data.versions.push(v);
    }
    return copy(data);
  };
  f.store.listCreatorCollections = async () => [];
  f.store.listCollectionWorks = async () => [];
  async function dispatch(method, path, body, options = {}) {
    const { session, editor, enabled, manager, query } = options;
    const actor = session === "other" ? "unrelated" : "owner";
    const adapter = createContentPreparationNodeHandler(
      {
        access: async (_request, _response, creator) =>
          actor === "owner" && editor !== false && creator === "creator",
        canManageCollections: async () => manager !== false,
        enabled: () => enabled !== false,
        durableDrafts: () => true,
        offerings: async () => [],
        destinations: async () => [{ id: "local" }],
        announcementDestinations: async () => [],
        managementUrl: () => "/studio/local",
        createService: () => service,
        createRelease: () => {
          throw Error("Only private draft routes are under test");
        },
      },
      async () => ({
        subject: {
          id: actor,
          roles: session === "customer" ? ["customer_account"] : [],
        },
        expiresAt: new Date(
          Date.now() + (session === "expired" ? -60000 : 60000),
        ).toISOString(),
      }),
      { publicBaseUrl: "https://example.invalid", maxJsonBodyBytes: 32768 },
    );
    const payload =
      typeof body === "string" ? body : JSON.stringify(body ?? {});
    const request = Readable.from([Buffer.from(payload)]);
    request.method = method;
    request.url =
      path +
      (query !== undefined ? "?creatorId=" + encodeURIComponent(query) : "");
    const before = { ...state(), method, path, payload, ...options };
    const headers = {};
    let reply;
    const response = {
      statusCode: 200,
      headersSent: false,
      setHeader: (key, value) => {
        headers[key.toLowerCase()] = value;
      },
      end(value) {
        assert(!this.headersSent);
        this.headersSent = true;
        reply = {
          status: this.statusCode,
          headers,
          body: value === undefined ? null : JSON.parse(value),
        };
      },
    };
    writes.length = 0;
    if (!(await adapter.handle(request, response))) {
      assert.equal(reply, undefined);
      check("unclaimed " + method + " " + path, before, { handled: false });
      return;
    }
    assert.ok(response.headersSent);
    assert.equal(headers["content-type"], "application/json; charset=utf-8");
    // The original transport sends early errors before routing. In Rust
    // they also receive the same private cache policy as authorized replies.
    if (!headers["cache-control"]) {
      assert([400, 401, 403, 413].includes(reply.status));
      headers["cache-control"] = "private, no-store";
    }
    assert.equal(headers["cache-control"], "private, no-store");
    const result = reply.body;
    if (result?.review) before.nonce = result.review.id;
    else if (result?.id) before.nonce = result.id;
    if (reply.status >= 400) assert.deepEqual(writes, []);
    check(method + " " + path + " " + reply.status, before, { reply, writes });
    return result;
  }
  const root = "/studio/content";
  const drafts = root + "/workflows";
  const scope = { query: "creator" };
  const get = (path, opts = scope) => dispatch("GET", path, undefined, opts);
  for (const path of [
    root + "/intake-capabilities",
    root + "/capabilities",
    root + "/presets",
    root + "/standalone-images",
    root + "/collections",
    drafts,
  ]) {
    await get(path);
    await dispatch("HEAD", "/api" + path + "/", undefined, scope);
  }
  await get(root + "/intake-capabilities", { ...scope, manager: false });
  await get(root + "/capabilities", { ...scope, manager: false });
  await get(root + "/presets/unknown/versions");
  await dispatch("PUT", drafts);
  await get(root + "/workflows-missing");
  await get(root + "/workflows//contents");
  await get(root + "/workflows/unknown");
  await get(root + "/workflows/%E0%A4");
  await get(root + "/workflows/%2F");
  await get(root + "/workflows/unknown/extra");
  await get(drafts, {});
  await get(drafts, { query: "different" });
  for (const session of ["expired", "customer", "other"]) {
    await dispatch("POST", drafts, "{malformed", { session });
    await dispatch("HEAD", drafts, undefined, { ...scope, session });
  }
  for (const payload of ["null", "42", "[]", "{bad", "[1]", "x".repeat(32769)])
    await dispatch("POST", drafts, payload, scope);
  const open = {
    creatorId: "creator",
    entry: { intent: "work" },
    operationId: "request-a",
  };
  await dispatch("POST", drafts, open, { enabled: false });
  await dispatch("POST", drafts, open, { editor: false });
  await dispatch("POST", drafts, open, { query: "foreign" });
  const first = await dispatch("POST", "/api" + drafts, open);
  assert.equal(first.state, "draft");
  const path = drafts + "/" + first.id;
  await dispatch("POST", drafts, open);
  await get(path);
  await get(
    root +
      "/WORKFLOWS/%" +
      first.id.charCodeAt(0).toString(16) +
      first.id.slice(1) +
      "/",
  );
  await get(path + "/contents");
  await get(drafts, { ...scope, enabled: false });
  await dispatch(
    "POST",
    path + "/uploads",
    { expectedRevision: 1, operationId: "stage", upload: {} },
    scope,
  );
  await dispatch(
    "POST",
    path + "/apply-reviewed-preset",
    { operationId: "no-review", expectedRevision: 1 },
    scope,
  );
  await dispatch(
    "POST",
    path + "/apply-preset",
    { operationId: "unknown", expectedRevision: 1, presetId: "unknown" },
    scope,
  );
  await dispatch(
    "POST",
    path + "/preset",
    { operationId: "not-ready", expectedRevision: 1, preset: { name: "New" } },
    scope,
  );
  await dispatch(
    "PATCH",
    root + "/presets/unknown",
    { expectedRevision: 1, operationId: "change", patch: { name: "Stale" } },
    scope,
  );
  await dispatch(
    "POST",
    path + "/objects/unknown/complete",
    { operationId: "unknown-object", expectedRevision: 1 },
    scope,
  );
  await dispatch("POST", path + "/resume", {}, { ...scope, enabled: false });
  await dispatch(
    "POST",
    path + "/review",
    { action: "save", expectedRevision: 1 },
    scope,
  );
  const partial = await dispatch(
    "POST",
    path + "/save",
    { operationId: "incomplete", expectedRevision: 1 },
    { ...scope, enabled: false },
  );
  assert.equal(partial.state, "draft");
  const edit = {
    operationId: "title",
    expectedRevision: partial.revision,
    patch: { title: "Part" },
  };
  await dispatch("PATCH", path, edit, { ...scope, enabled: false });
  const revised = await dispatch("PATCH", path, edit, scope);
  await dispatch("PATCH", path, edit, scope);
  await dispatch(
    "PATCH",
    path,
    { ...edit, patch: { title: "Conflict" } },
    scope,
  );
  const article = await dispatch(
    "POST",
    path + "/objects",
    {
      expectedRevision: revised.revision,
      operationId: "new-article",
      object: {
        media: "literature",
        title: "Writing",
        text: "No external effects",
      },
    },
    scope,
  );
  const refreshed = await dispatch(
    "POST",
    path + "/refresh-references",
    { expectedRevision: article.revision, operationId: "refresh" },
    scope,
  );
  await dispatch(
    "POST",
    path + "/cancel",
    { expectedRevision: refreshed.revision, operationId: "cancel" },
    scope,
  );
  await get(drafts);
  const sample = {
    ...state(),
    path: path + "/review",
    method: "POST",
    query: "creator",
    payload: '{"action":"publish"}',
  };
  check("publication review belongs to the release driver", sample, {
    releaseReview: true,
  });
}
