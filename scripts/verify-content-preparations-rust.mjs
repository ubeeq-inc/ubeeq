// The original private draft service supplies the commands, keys, receipts
// and writes. No live store, provider or publishing action is involved.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { publicationIdentityHash as digest } from "@ubeeq/persistence";
import { fixture } from "../packages/runtime/test/content-preparation-fixture.mjs";

import { contentWorkflowBlockers, inferContentArrangement } from "@ubeeq/core";
import { compareNativeReleaseReviews } from "./verify-native-release-review-rust.mjs";
import { compareAnnouncementDrafts } from "./verify-announcement-draft-rust.mjs";
import { compareReviewMedia } from "./verify-review-media-rust.mjs";
import { compareRepresentations } from "./verify-content-representations-rust.mjs";
import { compareReleaseCommands } from "./verify-content-release-commands-rust.mjs";
import { compareReviewedEdits } from "./verify-reviewed-edits-rust.mjs";
import { compareArchives } from "./verify-content-archives-rust.mjs";
import { compareHttp } from "./verify-content-editor-http-rust.mjs";
import { comparePresets } from "./verify-content-setup-presets-rust.mjs";
import { compareCommands } from "./verify-content-draft-commands-rust.mjs";

// Ask the existing service to choose the save transaction. Capture each
// logical effect in order, including the receipt for an incomplete draft.
function recordCommand(service, atomic) {
  const writes = [];
  const put = atomic.put.bind(atomic);
  atomic.put = async (kind, id, value) => {
    await put(kind, id, value);
    const name =
      kind === service.kind("creator")
        ? "putDraft"
        : kind === service.kind("creator", "operation")
          ? "insertOperation"
          : kind === service.kind("creator", "preset-version")
            ? "insertPresetVersion"
            : kind === service.kind("creator", "preset")
              ? "putPreset"
              : kind === service.kind("creator", "receipt")
                ? "insertReceipt"
                : undefined;
    assert.ok(name, kind);
    writes.push(
      copy({
        kind: name,
        ...(name === "insertReceipt" || name === "insertPresetVersion"
          ? { id }
          : {}),
        value,
      }),
    );
  };
  return writes;
}

const built = execFileSync(
  "cargo",
  [
    "build",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/content-preparations/Cargo.toml",
    "--example",
    "preparation",
    "--message-format=json",
  ],
  { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
);
const binary = built
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line))
  .find((r) => r.target?.name === "preparation" && r.executable).executable;
const copy = (v) => JSON.parse(JSON.stringify(v));
const inputs = [],
  results = [],
  names = [];
function check(label, input, expected) {
  names.push(label);
  inputs.push(copy(input));
  results.push(copy(expected));
}

// One frozen read set for each transaction of the reference handler. Keep
// the production code in charge of both interruption recovery and replay.
async function scenario(
  name,
  arrangement,
  items,
  { target, roles, metadata = false } = {},
) {
  const f = fixture(),
    { service, store, host, atomic } = f;
  const work = {},
    sourceFile = {},
    assets = {},
    collection = {};
  let organization = { revision: 4, folders: [] };
  let events = [],
    capture = false;
  const record = (op, data) => {
    if (capture) events.push(copy({ op, ...data }));
  };
  const readWork = store.getWork.bind(store);
  store.getWork = async (t, id) =>
    work[id] ? structuredClone(work[id]) : readWork(t, id);
  store.getCreatorCollection = async (t, id) =>
    structuredClone(collection[id] ?? null);
  store.getCollectionOrganization = async () => structuredClone(organization);
  store.getSourceFileById = async (id) => structuredClone(sourceFile[id]);
  store.listCanonicalAssetsByWork = async (t, id) =>
    structuredClone(assets[id] ?? []);
  store.commitCollectionOrganization = async (input) => {
    assert.equal(input.expectedRevision, organization.revision);
    record("organize", { input });
    organization = structuredClone(input.state);
    collection[input.collection.collectionId] = structuredClone(
      input.collection,
    );
  };
  store.listCreatorCollections = async () =>
    structuredClone(Object.values(collection));
  store.listCollectionWorks = async () => [];
  host.resolvedCollectionMembers = async () => [];
  host.inspectOriginal = async (file) => file.checksumSha256;
  host.contentMetadataWork = async (value, metadata) => ({
    ...value,
    tags: metadata.shared.tags,
  });
  host.recordImageCompatibility = async (value, asset, actorId) =>
    record("recordImageCompatibility", { work: value, asset, actorId });
  const create = store.createWork.bind(store),
    revise = store.commitWorkRevision.bind(store);
  store.createWork = async (value) => {
    record("createWork", { work: value });
    await create(value);
  };
  store.commitWorkRevision = async (value, previousRevision) => {
    record("reviseWork", { work: value, previousRevision });
    await revise(value, previousRevision);
  };
  store.commitAssetAttachment = async (input) => {
    record("attach", input);
    const list = (assets[input.work.workId] ??= []);
    assert.equal(input.attachment.position, list.length);
    list.push(structuredClone(input.asset));
    await revise(input.work, input.previousRevision);
  };
  for (const item of [
    ...items,
    ...(target ? [{ [target.kind]: target }] : []),
  ]) {
    if (item.sourceFileId) {
      const id = item.sourceFileId;
      sourceFile[id] = {
        fileId: id,
        creatorId: "creator",
        uploadState: "ready",
        sourceKind: "image",
        checksumSha256: digest([id]),
        storageKey: "private/" + id,
        mimeType: "image/png",
        originalFilename: id + ".png",
        sizeBytes: 128,
        metadata: { width: 10, height: 10 },
      };
    }
    for (const [ref, map, key] of [
      [item.work, work, "workId"],
      [item.collection, collection, "collectionId"],
    ]) {
      if (ref)
        map[ref.id] = {
          [key]: ref.id,
          tenantId: "tenant",
          creatorId: "creator",
          status: "draft",
          revision: ref.revision,
          title: "Existing",
          kind: "article",
          type: "collection",
        };
    }
  }
  let draft = await service.begin(
    "creator",
    "owner",
    "begin",
    target
      ? { intent: "add", target }
      : { intent: arrangement === "separate_works" ? "new" : arrangement },
  );
  for (const [i, item] of items.entries()) {
    draft = await service.addObject(
      "creator",
      draft.id,
      draft.revision,
      "write-" + i,
      item,
    );
  }
  if (arrangement === "separate_works" || roles) {
    const patch = { arrangement, arrangementConfirmed: true };
    if (roles)
      patch.classifications = draft.objects.map((item, i) => ({
        id: item.id,
        role: roles[i],
        targets: [],
      }));
    draft = await service.revise(
      "creator",
      draft.id,
      draft.revision,
      "revise",
      patch,
    );
  }
  const kinds = ["draft", "operation", "receipt"];
  const put = atomic.put.bind(atomic);
  if (metadata) {
    const settings = {
      ...draft.settings,
      metadata: { shared: { tags: ["one", "two"] }, overrides: [] },
    };
    draft = await service.revise(
      "creator",
      draft.id,
      draft.revision,
      "metadata",
      { settings },
    );
  }
  const read = () => {
    const rows = { draft: {}, operation: {}, receipt: {} };
    for (const [k, v] of f.rows) {
      const [kind, id] = JSON.parse(k);
      for (const type of kinds)
        if (service.kind("creator", type) === kind) rows[type][id] = v;
    }
    return copy({
      ...rows,
      home: "cell",
      id: draft.id,
      active: true,
      editor: true,
      manager: true,
      sourceFile,
      assets,
      collection,
      organization,
      work: {
        ...work,
        ...Object.fromEntries(f.works.map((w) => [w.workId, w])),
      },
    });
  };
  const request = {
    action: "save",
    expectedRevision: draft.revision,
    defaults: host.defaultSettings(),
    presets: await service.presets("creator"),
  };
  const input = { ...read(), ...request };
  const writes = recordCommand(service, atomic);
  const captureAcceptance = atomic.put;
  check(
    name + " blockers",
    { ...input, action: "blockers" },
    contentWorkflowBlockers(draft),
  );
  check(
    name + " inference",
    { ...input, action: "get" },
    { draft, inference: inferContentArrangement(draft.entry, draft.objects) },
  );
  // Revoke after the accepted parent commits. The next child must recheck
  // authority, preserving the entire parent command for the worker.
  atomic.put = async (kind, id, value) => {
    await captureAcceptance(kind, id, value);
    if (kind === service.kind("creator", "receipt") && id === "save")
      f.afterCommit(() => f.revoke());
  };
  await assert.rejects(
    service.saveDraft("creator", draft.id, draft.revision, "save"),
    (e) => e.code === "access_denied",
    name,
  );
  f.allow();
  let before = read();
  assert.equal(before.draft[draft.id].state, "accepted", name);
  const result = before.operation.save;
  check(name + " save decision", input, { result, writes });
  const web = {
    action: "http",
    method: "POST",
    query: "creator",
    enabled: false,
  };
  const workPath = "/studio/content/workflows/" + input.id;
  const recovery = { recover: input.id, operation: "save" };
  check(
    name + " private save through the gate",
    {
      ...input,
      ...web,
      path: workPath + "/save",
      payload: JSON.stringify({
        operationId: "save",
        expectedRevision: draft.revision,
      }),
    },
    { ...recovery, transaction: { result, writes } },
  );
  check(
    name + " private resume through the gate",
    { ...before, ...web, path: workPath + "/resume", payload: "{}" },
    { ...recovery, transaction: { result, writes: [] } },
  );
  check(
    name + " accepted replay",
    { ...before, ...request },
    { result, writes: [] },
  );
  const frames = [before];
  capture = true;
  atomic.put = async (kind, id, value) => {
    await put(kind, id, value);
    if (kind === service.kind("creator")) record("putDraft", { value });
    if (kind === service.kind("creator", "operation"))
      record("completeOperation", { value });
    if (kind === service.kind("creator", "receipt")) {
      record("insertReceipt", { id, value });
      const finished = value.result?.state === "draft";
      check(name + " #" + frames.length, before, { finished, writes: events });
      events = [];
      before = read();
      frames.push(before);
    }
  };
  assert.deepEqual(await service.recoverNext(), {
    kind: "content-preparation",
    creatorId: "creator",
    id: draft.id,
    state: "draft",
  });
  assert.deepEqual(events, []);
  assert.equal(await service.recoverNext(), undefined);
  check(name + " replay", read(), { finished: true, writes: [] });
  check(
    name + " completed save replay",
    { ...read(), ...request },
    { result, writes: [] },
  );
  return frames;
}

const first = { media: "article", title: "Bâtir un Été 🌿", text: "First" };
const second = { media: "literature", title: "Separate title", text: "Second" };
const file = (sourceFileId) => ({ sourceFileId });
const work = { kind: "work", id: "existing-work", revision: 3 };
const collection = {
  kind: "collection",
  id: "existing-collection",
  revision: 5,
};
const authored = await scenario("authored", "work", [first, second]);
const separate = await scenario("separate", "separate_works", [first, second]);
const group = await scenario("collection", "collection", [first, second]);
const images = await scenario("gallery", "work", [file("one"), file("two")]);
const support = await scenario(
  "cover and attachment",
  "work",
  [first, file("cover"), file("attachment")],
  { roles: ["original", "cover", "attachment"] },
);
const photo = await scenario("image collection", "collection", [
  file("photo"),
  second,
]);
const existing = await scenario("existing", "collection", [{ work }, second]);
const changes = await scenario("pending additions", "work", [first], {
  target: work,
});
const references = await scenario("child collections", "collection", [
  { collection },
  first,
]);

const annotated = await scenario("host metadata", "work", [first], {
  metadata: true,
});
const more = await scenario(
  "existing collection changes",
  "collection",
  [first, second],
  { target: collection },
);
const parts = await scenario("paragraph blocks", "work", [
  {
    ...first,
    body: [
      { type: "paragraph", text: "First" },
      { type: "paragraph", text: "Also" },
    ],
  },
]);

// The recovery command must not repair a corrupt or foreign journal by
// overwriting it. The error response has no writes or private values.
function fault(frame, label, edit, error = "revision_conflict") {
  const data = copy(frame);
  edit(data, data.draft[data.id], data.operation.save);
  check(label, data, { error });
}
for (const [i, frame] of separate.entries()) {
  fault(
    frame,
    "revoked before step " + i,
    (data) => {
      data.editor = false;
    },
    "access_denied",
  );
}
fault(
  group[0],
  "manager revoked",
  (data) => {
    data.manager = false;
  },
  "access_denied",
);
fault(
  group[1],
  "deleted creator",
  (data) => {
    data.active = false;
  },
  "access_denied",
);
fault(
  group[1],
  "other cell",
  (data) => {
    data.home = "other";
  },
  "access_denied",
);
fault(
  group[0],
  "tenant moved",
  (_, draft) => {
    draft.tenantId = "other";
  },
  "not_found",
);
fault(group[0], "unexpected parent", (_, draft, op) => {
  op.draft.id = "other";
});
fault(group[0], "another actor", (_, draft) => {
  draft.actorId = "other";
});
fault(group[0], "missing parent receipt", (data) => {
  delete data.receipt.save;
});
fault(group[0], "wrong operation digest", (data) => {
  data.receipt.save.digest = "other";
});
fault(group[0], "altered parent result", (data) => {
  data.receipt.save.result.draft.title = "other";
});
fault(group[0], "draft was edited", (_, draft) => {
  draft.title = "other";
});
fault(
  group[1],
  "read unavailable",
  (data) => {
    data.failRead = "receipt";
  },
  "unavailable",
);
fault(
  group[1],
  "draft no longer valid",
  (data) => {
    data.invalid = true;
  },
  "invalid_input",
);
fault(group[1], "invented progress", (_, draft) => {
  draft.objects[1].result = draft.objects[0].result;
});
fault(group[2], "skip first receipt", (data, draft) => {
  delete data.receipt[digest(["save", draft.objects[0].id])];
});
fault(authored[1], "child digest reused", (data, draft) => {
  data.receipt[digest(["save", draft.objects[0].id])].digest = "other";
});
fault(authored[1], "child result from other work", (data, draft) => {
  data.receipt[digest(["save", draft.objects[0].id])].result.id = "other";
});
fault(authored[1], "stale child", (data) => {
  Object.values(data.work)[0].revision++;
});
fault(authored[1], "foreign work", (data) => {
  Object.values(data.work)[0].creatorId = "other";
});
fault(authored[1], "moved work", (data) => {
  Object.values(data.work)[0].tenantId = "other";
});
fault(authored[1], "published work", (data) => {
  Object.values(data.work)[0].status = "published";
});
// The reference service does not reopen every completed child. Recovery
// tightens that behavior while the operation is still in progress.
fault(annotated[1], "single Work edited before completion", (data) => {
  Object.values(data.work)[0].revision++;
});
fault(separate[1], "unrelated next child cannot hide stale Work", (data) => {
  Object.values(data.work)[0].revision++;
});
fault(group[2], "first Work changed before membership commit", (data) => {
  const [first] = data.draft[data.id].units;
  data.work[first.id].revision++;
});
fault(images[2], "latest shared Work edited", (data) => {
  Object.values(data.work)[0].revision++;
});
fault(existing[1], "existing reference changed during recovery", (data) => {
  data.work[work.id].revision++;
});
fault(annotated[1], "new Work published before completion", (data) => {
  Object.values(data.work)[0].status = "published";
});
fault(annotated[1], "new Work archived before completion", (data) => {
  Object.values(data.work)[0].managementState = "archived";
});
fault(
  annotated[1],
  "missing committed Work",
  (data) => {
    data.work = {};
  },
  "not_found",
);
const editedAfterCompletion = copy(annotated.at(-1));
Object.values(editedAfterCompletion.work)[0].revision++;
check("completed replay after later edit", editedAfterCompletion, {
  finished: true,
  writes: [],
});
fault(authored.at(-1), "wrong completion receipt", (data) => {
  data.receipt[digest(["save", "complete"])].result.title = "wrong";
});
fault(existing[0], "stale reference", (data) => {
  data.work[work.id].revision++;
});
fault(
  changes[0],
  "archived target",
  (data) => {
    data.work[work.id].managementState = "archived";
  },
  "not_found",
);
fault(
  references[0],
  "foreign child collection",
  (data) => {
    data.collection[collection.id].creatorId = "other";
  },
  "not_found",
);
fault(references[1], "child changed after receipt", (data) => {
  data.collection[collection.id].revision++;
});
fault(annotated[0], "metadata changes ownership", (data) => {
  data.otherOwner = true;
});
fault(
  images[0],
  "restricted original",
  (data) => {
    data.sourceFile.one.restricted = true;
  },
  "content_held",
);
fault(
  images[1],
  "checksum changed",
  (data) => {
    data.sourceFile.two.checksumSha256 = "changed";
  },
  "content_held",
);
fault(
  support[0],
  "wrong cover owner",
  (data) => {
    data.sourceFile.cover.creatorId = "other";
  },
  "content_held",
);
fault(
  support[0],
  "missing attachment",
  (data) => {
    delete data.sourceFile.attachment;
  },
  "content_held",
);
fault(photo[2], "collection owned by another creator", (data, draft) => {
  const id = digest([draft.id, "collection"]).slice(0, 40);
  data.collection[id] = {
    collectionId: id,
    status: "draft",
    revision: 1,
    tenantId: "tenant",
    creatorId: "other",
  };
});
fault(more.at(-2), "collection revision changed", (data) => {
  data.collection[collection.id].revision++;
});
// Exercise the field limits even if every stored copy agrees on bad input.
for (const [label, edit] of [
  [
    "oversized title",
    (d) => {
      d.objects[0].title = "🌿".repeat(151);
    },
  ],
  [
    "unknown media",
    (d) => {
      d.objects[0].media = "unknown";
    },
  ],
  [
    "repeated destination",
    (d) => {
      d.settings.announce.destinationIds = ["a", "a"];
    },
  ],
  [
    "invalid role",
    (d) => {
      d.objects[0].role = "other";
    },
  ],
  [
    "invalid preview width",
    (d) => {
      d.settings.previewMaxWidth = 10001;
    },
  ],
  [
    "unrecognized access",
    (d) => {
      d.settings.access = "all";
    },
  ],
  [
    "invalid destination",
    (d) => {
      d.settings.publishDestinations[0].required = 1;
    },
  ],
  [
    "unapproved visibility",
    (d) => {
      d.settings.visibility = "unknown";
    },
  ],
  [
    "reused object ID",
    (d) => {
      d.objects[1].id = d.objects[0].id;
    },
  ],
]) {
  fault(
    authored[0],
    label,
    (data, draft, op) => {
      for (const record of [draft, op.draft, data.receipt.save.result.draft])
        edit(record);
    },
    "invalid_input",
  );
}
await compareCommands({ fixture, check, recordCommand });
await comparePresets({ fixture, check, recordCommand });
await compareHttp({ fixture, check, recordCommand });
await compareArchives({ fixture, check, recordCommand });
await compareReviewedEdits({ fixture, check, recordCommand });
await compareReleaseCommands({ fixture, check });
await compareRepresentations({ fixture, check });
await compareReviewMedia({ fixture, check });
await compareAnnouncementDrafts({ fixture, check });
await compareNativeReleaseReviews({ fixture, check });
const actual = JSON.parse(
  execFileSync(binary, [], {
    input: JSON.stringify(inputs),
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  }),
);
assert.equal(actual.length, results.length);
for (const [i, reply] of actual.entries()) {
  try {
    assert.deepEqual(reply, results[i]);
  } catch (error) {
    console.error("Differential case", names[i]);
    throw error;
  }
}
console.log(
  "Verified",
  actual.length,
  "private preparation steps, interruptions and replays.",
);
