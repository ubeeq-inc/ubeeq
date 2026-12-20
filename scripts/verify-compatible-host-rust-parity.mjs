// Compare the retained host contract without opening an HTTP connection.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  availableUbeeqCapabilities,
  validateUbeeqDiscovery,
} from "@ubeeq/integrations";
import {
  ubeeqWorkSortKey,
  validateUbeeqWorkPageOptions,
} from "@ubeeq/persistence";

const base = {
  instance: "stable",
  origin: "https://HOST.example:443",
  endpoint: "https://id.example/authorize?flow=login",
};
const work = {
  tenantId: "tenant",
  creatorId: "space",
  workId: "item",
  title: "Example",
  revision: 3,
  updatedAt: "2026-01-01T00:00:00.000Z",
  kind: "article",
  status: "draft",
  metadata: { private: "excluded" },
};
const cases = [
  {},
  base,
  { ...base, origin: "https://host.example/" },
  { ...base, instance: "invalid id" },
  { ...base, instance: "🙂".repeat(101) },
  { ...base, endpoint: undefined },
];
for (const address of [
  "http://host.example",
  "https://example.test/private",
  "https://usr@host.example",
  "https://host.example#fragment",
  "https://host.example?key=value",
  "javascript:ignored",
  "https://localhost.",
  "https://node.Local",
  "https://a.localhost",
  "https://intranet",
  "https://0.0.0.0",
  "https://0x7f000001",
  "https://10.88.1.7",
  "https://100.63.255.255",
  "https://100.64.0.0",
  "https://100.127.255.255",
  "https://100.128.0.1",
  "https://169.254.1.2",
  "https://172.16.1.3",
  "https://172.31.255.255",
  "https://172.32.0.1",
  "https://192.0.0.0",
  "https://192.0.2.4",
  "https://192.88.99.22",
  "https://192.168.42.17",
  "https://198.18.0.0",
  "https://198.19.255.255",
  "https://198.51.100.1",
  "https://203.0.113.1",
  "https://224.0.0.1",
  "https://255.255.255.255",
  "https://[::1]",
  "https://[::ffff:10.0.0.1]",
  "https://[2001:1ff::1]",
  "https://[2001:200::1]",
  "https://[2001:db8::2]",
  "https://[2002::1]",
  "https://[3fff:fff::1]",
  "https://[3fff:1000::1]",
  "https://[4000::]",
  "https://[fd00::1]",
  "https://例.example",
]) {
  cases.push(
    { ...base, origin: address },
    { ...base, endpoint: address },
    { ...base, endpoint: address, local: true },
  );
}
const after = { updatedAt: work.updatedAt, workId: work.workId };
const original = {
  v: 1,
  instanceId: "stable",
  accountId: "actor",
  spaceId: "space",
  after,
};
const encode = (value) =>
  Buffer.from(JSON.stringify(value)).toString("base64url");
for (const limit of [
  undefined,
  "1",
  "25",
  "99",
  "100",
  "0",
  "01",
  "101",
  "",
  " 1",
  "-1",
  "2.0",
  "1e2",
]) {
  cases.push({ ...base, work, limit });
}
for (const change of [
  {},
  { v: 2 },
  { instanceId: "next" },
  { spaceId: "other" },
  { accountId: "other" },
  { after: null },
  ...["", "line\nbreak", "a".repeat(501), "ok#name", "second🙂"].map(
    (workId) => ({ after: { ...after, workId } }),
  ),
  ...[
    "invalid",
    "2026#10#10",
    "Dec 17 2026",
    "2025-02-31",
    "2024-02-29T01:30:00+02:00",
    "0",
    "x".repeat(101),
  ].map((updatedAt) => ({ after: { ...after, updatedAt } })),
]) {
  cases.push({ ...base, work, cursor: encode({ ...original, ...change }) });
}
for (const cursor of ["", "bad!", "e30", "A".repeat(4097)])
  cases.push({ ...base, work, cursor });
for (const change of [
  { status: "deleted" },
  { tenantId: "other" },
  { creatorId: "other" },
])
  cases.push({ ...base, work: { ...work, ...change } });

function reference({ instance, origin, endpoint, local, limit, cursor, work }) {
  if (!instance && !origin && !endpoint) return null;
  try {
    const selected = ["inventory.read"];
    const discovery = validateUbeeqDiscovery(
      {
        instanceId: instance,
        canonicalOrigin: origin,
        apiBaseUrl: origin + "/ubeeq/v1",
        authorizationEndpoint: endpoint,
        service: "sample",
        protocolVersions: ["1.0"],
        capabilities: selected,
        extensions: {
          authentication: "existing-session-bearer",
          inventory: "work-metadata-v1",
        },
      },
      {
        requestedOrigin: origin,
        production: !local,
        allowPrivateNetwork: !!local,
        trustedEndpointOrigins: [new URL(endpoint).origin],
      },
    );
    if (!work) return discovery;
    const space = {
      instanceId: instance,
      remoteAccountId: "actor",
      remoteSpaceId: "space",
    };
    const target = {
      ...space,
      capabilities: availableUbeeqCapabilities(
        selected,
        discovery.capabilities,
        selected,
      ),
    };
    const count =
      limit === undefined
        ? 50
        : /^[1-9][0-9]{0,2}$/.test(limit)
          ? Number(limit)
          : NaN;
    let after;
    if (cursor !== undefined) {
      if (cursor.length > 4096 || !/^[A-Za-z0-9_-]+$/.test(cursor))
        throw new Error();
      const parsed = JSON.parse(Buffer.from(cursor, "base64url").toString());
      if (
        parsed.v !== 1 ||
        parsed.instanceId !== instance ||
        parsed.accountId !== space.remoteAccountId ||
        parsed.spaceId !== space.remoteSpaceId ||
        !parsed.after
      )
        throw new Error();
      after = parsed.after;
    }
    validateUbeeqWorkPageOptions({ limit: count, after });
    const items = [work]
      .filter(
        (w) =>
          w.creatorId === space.remoteSpaceId &&
          w.tenantId === "tenant" &&
          w.status !== "deleted",
      )
      .map(({ workId, revision, title, kind, status, updatedAt }) => ({
        workId,
        revision: String(revision),
        title,
        kind,
        status,
        updatedAt,
      }));
    const nextCursor = encode({
      ...original,
      after: { workId: "item#2", updatedAt: "2026-01-02T03:04:05.000Z" },
    });
    return {
      target,
      limit: count,
      after: after ? ubeeqWorkSortKey(after) : null,
      page: { ...space, items, nextCursor },
    };
  } catch {
    return { rejected: true };
  }
}

const lines = execFileSync(
  "cargo",
  [
    "+1.100.0",
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/compatible-host/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: cases.map((c) => JSON.stringify(c)).join("\n") + "\n",
    encoding: "utf8",
  },
)
  .trimEnd()
  .split("\n");
assert.equal(lines.length, cases.length);
let rejected = 0;
cases.forEach((c, i) => {
  const expected = reference(c);
  assert.deepEqual(JSON.parse(lines[i]), expected, "Fixture " + i);
  if (expected?.rejected) rejected++;
});
console.log(
  "Matched " +
    cases.length +
    " compatible host cases, including " +
    rejected +
    " rejections.",
);
