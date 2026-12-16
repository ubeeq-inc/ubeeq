// Use the actual editor, including generated preset IDs and immutable history.
// Fixture setup is independent of the Rust planner.
import assert from "node:assert/strict";

const copy = (value) => JSON.parse(JSON.stringify(value));
export async function comparePresets({ fixture, check, recordCommand }) {
  const f = fixture(),
    { atomic, service, host } = f;
  const setup = {
    profile: {
      shared: { isAiGenerated: true, tags: ["studio"] },
      overrides: [
        { destination: "native", values: { noAi: true } },
        {
          destination: "private",
          publicationId: "one-publication",
          values: { tags: ["must-not-copy"] },
        },
      ],
    },
    publicationSettings: [
      {
        destination: "local",
        accountId: "account",
        galleries: ["group"],
        values: { allowComments: true },
      },
    ],
  };
  host.captureSetup = async () => copy(setup);
  const authored = await f.authored();
  const saved = await service.saveDraft(
    "creator",
    authored.id,
    authored.revision,
    "save",
  );
  let target = await service.begin("creator", "owner", "begin-other", {
    intent: "work",
  });
  const draftKind = service.kind("creator");
  const frame = (request) => {
    const state = {
      active: true,
      home: "cell",
      editor: true,
      manager: true,
      work: Object.fromEntries(f.works.map((w) => [w.workId, w])),
      draft: {},
      receipt: {},
      versions: [],
      presets: [],
      setup,
      ...request,
    };
    for (const [k, v] of f.rows) {
      const [kind, id] = JSON.parse(k);
      if (kind === draftKind) state.draft[id] = v;
      if (kind === service.kind("creator", "receipt")) state.receipt[id] = v;
      if (kind === service.kind("creator", "preset")) state.presets.push(v);
      if (kind === service.kind("creator", "preset-version"))
        state.versions.push(v);
    }
    return copy(state);
  };
  const writes = recordCommand(service, atomic);
  let count = 0;
  async function step(action, row, fields, rejection) {
    writes.length = 0;
    const key = "test-" + ++count;
    const request = {
      action,
      id: row.id,
      op: key,
      expectedRevision: row.revision,
      newId: "fresh-id",
      ...fields,
    };
    const before = frame(request);
    const invoke = () => {
      const args = ["creator", row.id, row.revision, key];
      if (action === "capture")
        return service.capturePreset(...args, request.input);
      if (action === "change")
        return service.revisePreset(...args, request.input);
      return service.applyPreset(...args, request.presetId, request.reviewed);
    };
    if (rejection) {
      await assert.rejects(invoke(), (error) => {
        assert.equal(error.code, rejection, error.stack);
        check(action + " rejected " + rejection, before, {
          failure: {
            status: error.status ?? 400,
            code: error.code,
            message: error.message,
          },
        });
        return true;
      });
      assert.deepEqual(writes, []);
      return;
    }
    const result = copy(await invoke());
    if (action === "capture") before.newId = result.id;
    check(action + " effects " + key, before, { result, writes });
    const after = frame(request);
    const n = writes.length;
    assert.deepEqual(copy(await invoke()), result);
    assert.equal(writes.length, n);
    check(action + " replay " + key, after, { result, writes: [] });
    check(
      action + " revoked " + key,
      { ...after, editor: false },
      {
        failure: {
          status: 403,
          code: "access_denied",
          message: "Content preparation access denied.",
        },
      },
    );
    if (action !== "apply") {
      check(
        action + " list",
        { ...after, action: "presets" },
        await service.presets("creator"),
      );
      check(
        action + " history",
        { ...after, action: "versions", id: result.id },
        await service.presetVersions("creator", result.id),
      );
      const corrupt = copy(after);
      corrupt.versions.find(
        (p) => p.id === result.id && p.revision === result.revision,
      ).name = "changed";
      check(action + " corrupt history", corrupt, {
        failure: {
          status: 409,
          code: "revision_conflict",
          message:
            "This preparation changed. Reload its current draft before saving.",
        },
      });
    }
    return { result, request };
  }
  const capture = (row, name, isDefault = false, code) =>
    step("capture", row, { input: { name, isDefault } }, code);
  const change = (row, input, code) => step("change", row, { input }, code);
  const apply = (row, id, version, code) =>
    step("apply", row, { presetId: id, reviewed: version }, code);

  await capture(target, "Unsaved", false, "preset_incompatible");
  await capture(saved, " ".repeat(3), false, "invalid_input");
  const first = await capture(saved, "  Article  ", true);
  assert.equal(first.result.name, "Article");
  assert.equal(first.result.applicability.media, "article");
  assert(!JSON.stringify(first.result).includes("must-not-copy"));
  const second = await capture(saved, "Other", true);
  const demoted = (await service.presets("creator")).find(
    (p) => p.id === first.result.id,
  );
  assert.equal(demoted.revision, 2);
  assert.equal(demoted.isDefault, false);
  check("capture after default moved", frame(first.request), {
    result: first.result,
    writes: [],
  });
  await change(first.result, { name: "Stale" }, "revision_conflict");
  await change(demoted, { isDefault: 1 }, "invalid_input");
  await change(demoted, { settings: {} }, "invalid_input");
  await change(
    demoted,
    { workflowId: target.id, workflowRevision: target.revision },
    "preset_incompatible",
  );
  const { result: renamed } = await change(demoted, {
    name: "New version",
    workflowId: saved.id,
    workflowRevision: saved.revision,
    isDefault: true,
  });
  await apply(target, renamed.id, renamed.revision, "preset_incompatible");
  target = await service.addObject(
    "creator",
    target.id,
    target.revision,
    "next-article",
    { text: "Draft two", media: "article" },
  );
  await apply(target, renamed.id, 0, "invalid_input");
  await apply(target, renamed.id, 2, "revision_conflict");
  const reviewed = await apply(target, renamed.id, renamed.revision);
  const legacy = await apply(reviewed.result, second.result.id);
  const { result: archived } = await change(renamed, {
    archived: true,
    isDefault: true,
  });
  assert.equal(archived.isDefault, false);
  await apply(
    legacy.result,
    renamed.id,
    renamed.revision,
    "preset_incompatible",
  );
  check("accepted review survives archive", frame(reviewed.request), {
    result: reviewed.result,
    writes: [],
  });
  const restored = await change(archived, { archived: false, isDefault: true });
  assert.equal(restored.result.revision, 5);
  const draft = copy(saved);
  draft.id = "ready";
  draft.settings = {
    ...draft.settings,
    access: "private",
    offerId: "offering-private",
    commerceOffer: { id: "old-offer", environment: "sandbox" },
    metadata: {
      shared: { isMature: false },
      descriptionPattern: "For {creator}",
      overrides: [],
    },
    visibility: "unlisted",
    announce: {
      ...draft.settings.announce,
      media: { mode: "cover", altText: "Cover" },
      timing: { mode: "after_publication", timeZone: "Etc/UTC" },
    },
  };
  await atomic.put(draftKind, draft.id, draft);
  const reusable = await capture(draft, "Reusable");
  assert.equal(reusable.result.settings.offerId, undefined);
  assert.equal(reusable.result.settings.commerceOffer, undefined);
  for (const [text, expected] of [
    ["Preview for {title}", undefined],
    ["See https://example.invalid/", "invalid_input"],
  ]) {
    draft.settings.announce.template = {
      blocks: [{ id: "intro", type: "paragraph", text }],
    };
    await atomic.put(draftKind, draft.id, draft);
    await capture(draft, "Notice", false, expected);
  }
}
