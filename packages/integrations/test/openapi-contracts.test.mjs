import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";

test("@ubeeq/integrations exports OpenAPI 3.1 contract types and constants via ESM and CJS", async () => {
  const esmMain = await import("@ubeeq/integrations");
  const esmContracts = await import("@ubeeq/integrations/contracts");
  const require = createRequire(import.meta.url);
  const cjsMain = require("@ubeeq/integrations");
  const cjsContracts = require("@ubeeq/integrations/contracts");

  for (const mod of [esmMain, esmContracts, cjsMain, cjsContracts]) {
    assert.equal(mod.OPENAPI_VERSION, "3.1.0");
    assert.equal(mod.OPENAPI_CONTRACT_VERSION, "0.1.0");
    assert.equal(mod.TARGET_PROVIDER_SLUGS.length, 36);
    assert.equal(mod.JOB_STATES.length, 14);
    assert.equal(mod.REMOTE_STATES.length, 6);
    assert.equal(mod.STEP_OUTCOME_KINDS.length, 7);
    assert.ok(mod.TAGGED_OPERATION_NAMES.includes("publish"));
    assert.ok(mod.TAGGED_OPERATION_NAMES.includes("organization_publish"));
    assert.ok(mod.TAGGED_OPERATION_NAMES.includes("handoff"));
    assert.ok(mod.TAGGED_OPERATION_NAMES.includes("membership_sync"));
    assert.equal(mod.OPENAPI_ENDPOINTS.submitOperation.requiresIdempotencyKey, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.reconcileJob.requiresIfMatch, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.createConnection.requiresNoStore, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.ingestProviderWebhook.securityScope, "public_ingress");
    assert.equal(mod.OPENAPI_ENDPOINTS.listProviders.securityScope, "creator_scoped");
  }
});
