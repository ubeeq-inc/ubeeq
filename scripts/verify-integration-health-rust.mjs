// A deterministic clock lets both libraries exercise the boundaries exactly.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { projectIntegrationAccountHealth } from "../packages/integrations/dist/account-health.js";

process.env.TZ = "UTC";
const nowMs = Date.parse("2026-08-25T12:00:00.000Z");
const at = (offset) => new Date(nowMs + offset).toISOString();
const times = [
  undefined,
  "",
  "missing",
  at(-1),
  at(0),
  at(1),
  at(1000),
  at(1001),
  "2026-08-25T07:00:00-05:00",
  "2026-08-25T12:00:00",
  "Tue, 25 Aug 2026 12:00:00 GMT",
];
const rows = [];
const expected = [];
for (const connectionStatus of [
  "connected",
  "disabled",
  "authentication_required",
  "rate_limited",
  "temporarily_unavailable",
  "custom_state",
])
  for (const tokenExpiresAt of times)
    for (const rateLimitedUntil of [undefined, "missing", at(-1), at(0), at(1)])
      for (const expiryWarningWindowMs of [0, 0.5, 1000])
        for (const issue of [false, true]) {
          const account = {
            connectionStatus,
            tokenExpiresAt,
            rateLimitedUntil,
            ...(issue
              ? {
                  lastSuccessfulSyncAt: at(-3600000),
                  lastSyncAttemptAt: at(-60000),
                  grantedScopes: ["read", "é", "read"],
                  lastIssue: {
                    code: "delayed",
                    message: "Delayed",
                    remediation: "Wait",
                    occurredAt: at(-60000),
                  },
                }
              : {}),
          };
          const options = { nowMs, expiryWarningWindowMs };
          rows.push(JSON.stringify({ account, ...options }));
          expected.push(
            JSON.parse(
              JSON.stringify(projectIntegrationAccountHealth(account, options)),
            ),
          );
        }

const result = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--example",
    "project",
    "--manifest-path",
    "rust/packages/integration-health/Cargo.toml",
  ],
  {
    input: rows.join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  },
);
if (result.error) throw result.error;
assert.equal(result.status, 0, result.stderr);
const lines = result.stdout.trim().split("\n");
assert.equal(lines.length, expected.length);
for (const [index, line] of lines.entries())
  assert.deepEqual(JSON.parse(line), expected[index], rows[index]);
console.log(
  "Compared",
  rows.length,
  "credential-free account health projections.",
);
