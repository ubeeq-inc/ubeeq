// Compare the retained DynamoDB record layout and deltas without a live
// client. Split query pages and current rows are the original store's input.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { collectionMetadata as metadata } from "@ubeeq/core";
import { DynamoCollectionMetadataStore } from "../adapters/aws/dist/collection-metadata-store.js";

const cwd = fileURLToPath(new URL("../", import.meta.url));
const groups = [
  "connections",
  "snapshots",
  "proposals",
  "provenance",
  "audit",
  "executions",
  "commands",
];
const PK = "TENANT#tenant#COLLECTION_METADATA#collection";
const graphKey = { PK: "COLLECTION_METADATA_GRAPH#INSTALLATION", SK: "ROUTES" };
const cases = [],
  expected = [];
let pages = 0;
async function compare(rows, input, graph) {
  const tableName = "fixture";
  const store = new DynamoCollectionMetadataStore({
    tableName,
    client: {
      async send(command) {
        const { input: q } = command;
        assert.equal(q.TableName, tableName);
        assert.equal(q.ConsistentRead, true);
        if (command.constructor.name === "GetCommand") {
          assert.deepEqual(q.Key, graphKey);
          return { Item: graph };
        }
        assert.equal(command.constructor.name, "QueryCommand");
        assert.equal(q.ExpressionAttributeValues[":pk"], PK);
        pages++;
        const start = q.ExclusiveStartKey?.offset ?? 0;
        const end = start + 3;
        return {
          Items: structuredClone(rows.slice(start, end)),
          LastEvaluatedKey: end < rows.length ? { offset: end } : undefined,
        };
      },
    },
    async boundaryItems() {
      throw new Error("Unexpected commit");
    },
  });
  const req = {
    tenantId: "tenant",
    creatorId: "creator",
    collectionId: "collection",
    expectedCollectionRevision: 0,
    ...input,
  };
  cases.push({ rows, input: req, graph });
  const before = await store.getCollectionMetadata(
    req.tenantId,
    req.collectionId,
  );
  const savedGraph = await store.getCollectionMetadataGraph(req.tenantId);
  try {
    const writes = await store.transactionItems(req);
    const items = writes.map((w) => w.Put.Item);
    expected.push({ before, graph: savedGraph, items });
    return items;
  } catch (e) {
    if (!(e instanceof metadata.CollectionMetadataError)) throw e;
    expected.push({ code: e.code, message: e.message });
  }
}
for (let n = 0; n < 24; n++) {
  const state = {
    ...metadata.emptyMetadataState(),
    initialized: true,
    revision: 1,
    published: {
      ["link" + n]: { values: { title: "Spaced " + n }, nativeRevision: 0 },
    },
  };
  for (const group of groups) {
    state[group] = Array.from({ length: (n % 4) + 1 }, (_, j) => ({
      id: "record#" + j + " 🖋",
      before: n + j,
      label: "Å",
      optional: null,
    }));
  }
  const graph = {
    revision: 1,
    routes: [{ from: "native:tenant:collection", to: "endpoint-" + n }],
  };
  const items = await compare([], {
    state,
    graph,
    expectedRevision: 0,
    expectedGraphRevision: 0,
  });
  const graphRow = items.at(-1);
  const rows = items
    .slice(0, -1)
    .sort((a, b) => Buffer.compare(Buffer.from(a.SK), Buffer.from(b.SK)));
  const edit = structuredClone(state);
  edit.revision++;
  edit.connections[0].status = "PAUSED";
  edit.proposals[0].attempts = n;
  edit.commands.push({ id: "new-" + n, hash: "payload" });
  edit.audit.push({ id: "event-" + n, action: "paused" });
  const input = {
    state: edit,
    expectedRevision: 1,
    expectedCollectionRevision: 4,
    collection: {
      tenantId: "tenant",
      creatorId: "creator",
      collectionId: "collection",
      revision: 5,
    },
  };
  if (n % 2) {
    input.graph = { revision: 2, routes: [] };
    input.expectedGraphRevision = 1;
  }
  await compare(rows, input, graphRow);
  await compare(
    rows,
    { state: { ...state, revision: 2 }, expectedRevision: 1 },
    graphRow,
  );
  const group = ["snapshots", "provenance", "audit", "executions", "commands"][
    n % 5
  ];
  const changed = structuredClone(edit);
  changed[group][0].before++;
  await compare(rows, { ...input, state: changed }, graphRow);
  const removed = structuredClone(edit);
  removed[group].shift();
  await compare(rows, { ...input, state: removed }, graphRow);
  await compare(
    rows,
    { state: { ...state, revision: 3 }, expectedRevision: 2 },
    graphRow,
  );
}
const out = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--locked",
      "--offline",
      "--quiet",
      "--manifest-path",
      "rust/adapters/aws-collection-metadata/Cargo.toml",
      "--example",
      "store",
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
for (const [i, got] of out.entries())
  assert.deepEqual(
    got,
    expected[i],
    "Collection metadata persistence case " + i,
  );
console.log(
  "Matched",
  out.length,
  "metadata persistence cases,",
  expected.filter((x) => x.code).length,
  "rejections and",
  expected.reduce((n, x) => n + (x.items?.length ?? 0), 0),
  "DynamoDB items using",
  pages,
  "local query pages.",
);
