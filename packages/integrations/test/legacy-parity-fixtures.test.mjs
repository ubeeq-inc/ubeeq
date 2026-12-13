import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  CredentialEnvelopeError,
  decryptCredentialEnvelope,
  deriveIntegrationAccountHealth,
  encryptCredentialEnvelope,
  projectIntegrationAccountHealth,
} from "../dist/esm/index.js";

const testDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(testDir, "../../..");
const fixtureDir = resolve(repoRoot, "migration/fixtures/integrations");
const secretPatterns = [
  /AKIA[0-9A-Z]{16}/,
  /ghp_[A-Za-z0-9]{20,}/,
  /sk_live_[A-Za-z0-9]{16,}/,
  /xox[baprs]-[A-Za-z0-9-]+/,
  /BEGIN [A-Z ]*PRIVATE KEY/,
  /Bearer [A-Za-z0-9._-]{12,}/,
];

test("versioned M1a integration parity fixtures parse and enforce contract invariants", () => {
  const manifest = JSON.parse(readFileSync(resolve(fixtureDir, "manifest.json"), "utf8"));
  assert.equal(manifest.schemaVersion, 1);
  assert.equal(manifest.fixtures.length, 4);

  const byId = new Map();
  for (const entry of manifest.fixtures) {
    for (const sourceRel of entry.sources) {
      assert.ok(existsSync(resolve(repoRoot, sourceRel)), `Missing manifest source: ${sourceRel}`);
    }
    const raw = readFileSync(resolve(fixtureDir, entry.path), "utf8");
    for (const pattern of secretPatterns) {
      assert.doesNotMatch(raw, pattern, `Secret pattern matched in ${entry.path}`);
    }
    const data = JSON.parse(raw);
    assert.equal(data.schemaVersion, 1);
    byId.set(entry.id, data);
  }

  const persistence = byId.get("persistence-records");
  assert.ok(persistence.integrationAccountRecord.credentialReference.startsWith("vault://"));
  const persistenceSource = readFileSync(resolve(repoRoot, "packages/persistence/src/index.ts"), "utf8");
  for (const iface of ["IntegrationAccountRecord", "SyncCursorRecord", "IntegrationJobRecord", "HostRecord"]) {
    assert.match(persistenceSource, new RegExp(`export interface ${iface}\\b`));
  }
  const tablesSource = readFileSync(resolve(repoRoot, "packages/integrations/src/local-connector-tables.ts"), "utf8");
  for (const table of persistence.localConnectorTables) {
    assert.ok(tablesSource.includes(`'${table}'`), `Missing SQLite table ${table} in local-connector-tables.ts`);
  }
  assert.deepEqual(
    deriveIntegrationAccountHealth({
      ...persistence.accountHealth.deriveIntegrationAccountHealthInput,
      now: new Date(persistence.accountHealth.deriveIntegrationAccountHealthInput.nowIso),
    }),
    {
      ...persistence.accountHealth.deriveIntegrationAccountHealthExpected,
      tokenExpiresAt: persistence.accountHealth.deriveIntegrationAccountHealthInput.tokenExpiresAt,
      cooldownUntil: undefined,
      lastSuccessfulSyncAt: persistence.accountHealth.deriveIntegrationAccountHealthInput.lastSuccessfulSyncAt,
    }
  );
  const projected = projectIntegrationAccountHealth(
    persistence.accountHealth.projectIntegrationAccountHealthInput,
    {
      expiryWarningWindowMs: persistence.accountHealth.projectIntegrationAccountHealthInput.expiryWarningWindowMs,
      nowMs: persistence.accountHealth.projectIntegrationAccountHealthInput.nowMs,
    }
  );
  assert.equal(projected.token.status, "expires_soon");
  assert.equal(projected.state, "attention");

  const envelopeFixture = byId.get("credential-envelope");
  const envelopeSource = readFileSync(resolve(repoRoot, "packages/integrations/src/credential-envelope.ts"), "utf8");
  assert.match(envelopeSource, /aes-256-gcm/);
  assert.match(envelopeSource, /\["v1".*\]\.join\("\."\)/);
  assert.match(envelopeSource, /key\.byteLength !== 32/);
  const key = Buffer.from(envelopeFixture.syntheticSample.testKeyHex32Bytes, "hex");
  const encrypted = encryptCredentialEnvelope(envelopeFixture.syntheticSample.plaintextJson, key);
  assert.match(encrypted, /^v1\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/);
  assert.equal(decryptCredentialEnvelope(encrypted, key), envelopeFixture.syntheticSample.plaintextJson);
  for (const bad of envelopeFixture.syntheticSample.invalidEnvelopes) {
    assert.throws(() => decryptCredentialEnvelope(bad, key), CredentialEnvelopeError);
  }

  const vimeo = byId.get("vimeo-crate-contracts");
  const vimeoUploadRs = readFileSync(resolve(repoRoot, "rust/integrations/vimeo/src/upload.rs"), "utf8");
  const vimeoVideoRs = readFileSync(resolve(repoRoot, "rust/integrations/vimeo/src/video.rs"), "utf8");
  assert.match(vimeoUploadRs, /CHUNK_BYTES:\s*usize\s*=\s*8\s*\*\s*1024\s*\*\s*1024/);
  assert.match(vimeoUploadRs, /MAX_SAFE_INTEGER:\s*u64\s*=\s*9_007_199_254_740_991/);
  assert.equal(vimeo.uploadUrlPolicy.chunkBytes, 8 * 1024 * 1024);
  assert.equal(vimeo.remoteStateTransitions.length, 5);
  for (const row of vimeo.remoteStateTransitions) {
    if (row.expected) {
      assert.ok(vimeoVideoRs.includes(`"${row.expected}"`), `Missing Vimeo state ${row.expected} in video.rs`);
    }
  }

  const httpContracts = byId.get("reference-http-contracts");
  const serverTs = readFileSync(resolve(repoRoot, "packages/runtime/src/server.ts"), "utf8");
  const referenceApiRs = readFileSync(resolve(repoRoot, "deployments/aws-serverless/migration-control-rust/src/reference_api.rs"), "utf8");
  const exportRoute = httpContracts.routes.find((route) => route.path === "/v1/exports/me");
  assert.ok(exportRoute, "Missing /v1/exports/me route");
  assert.deepEqual(exportRoute.integrationAccountsRedaction, {
    omittedFields: ["credentialReference"],
    credentialExcluded: true,
  });
  assert.ok(!("credentialReference" in exportRoute.integrationAccountsRedaction));
  assert.match(serverTs, /credentialReference:\s*_credentialReference[\s\S]*credentialExcluded:\s*true/);
  assert.match(referenceApiRs, /fields\.remove\("credentialReference"\);\s*fields\.insert\("credentialExcluded"\.into\(\),\s*json!\(true\)\);/);
  for (const expectedPath of [
    "/v1/websites/hosting-connections*",
    "/v1/websites/catalogue",
    "/v1/websites/*/hosting*",
    "/api/webhooks/paypal/:connectionId",
  ]) {
    assert.ok(httpContracts.routes.some((route) => route.path === expectedPath), `Missing route ${expectedPath}`);
  }
  assert.ok(serverTs.includes("/v1/websites/hosting-connections"));
  assert.ok(serverTs.includes("/v1/websites/catalogue"));
  assert.ok(serverTs.includes("=== 'hosting'") || serverTs.includes("==='hosting'"));
});
