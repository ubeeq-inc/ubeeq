import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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
const fixtureDir = resolve(testDir, "../../../migration/fixtures/integrations");

test("versioned M1a integration parity fixtures parse and enforce contract invariants", () => {
  const manifest = JSON.parse(readFileSync(resolve(fixtureDir, "manifest.json"), "utf8"));
  assert.equal(manifest.schemaVersion, 1);
  assert.equal(manifest.fixtures.length, 4);

  const byId = new Map();
  for (const entry of manifest.fixtures) {
    const data = JSON.parse(readFileSync(resolve(fixtureDir, entry.path), "utf8"));
    assert.equal(data.schemaVersion, 1);
    byId.set(entry.id, data);
  }

  const persistence = byId.get("persistence-records");
  assert.ok(persistence.integrationAccountRecord.credentialReference.startsWith("vault://"));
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
  const key = Buffer.from(envelopeFixture.syntheticSample.testKeyHex32Bytes, "hex");
  const encrypted = encryptCredentialEnvelope(envelopeFixture.syntheticSample.plaintextJson, key);
  assert.match(encrypted, /^v1\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/);
  assert.equal(decryptCredentialEnvelope(encrypted, key), envelopeFixture.syntheticSample.plaintextJson);
  for (const bad of envelopeFixture.syntheticSample.invalidEnvelopes) {
    assert.throws(() => decryptCredentialEnvelope(bad, key), CredentialEnvelopeError);
  }

  const vimeo = byId.get("vimeo-crate-contracts");
  assert.equal(vimeo.uploadUrlPolicy.chunkBytes, 8 * 1024 * 1024);
  assert.equal(vimeo.remoteStateTransitions.length, 5);

  const httpContracts = byId.get("reference-http-contracts");
  assert.ok(httpContracts.routes.some((route) => route.path === "/api/webhooks/paypal/:connectionId"));
});
