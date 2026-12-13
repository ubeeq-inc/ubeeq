import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const testDir = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(testDir, "..");

test("@ubeeq/studio-ui exports browser-safe OpenAPI 3.1 contracts via ESM and CJS", async () => {
  const esmMain = await import("@ubeeq/studio-ui");
  const esmContracts = await import("@ubeeq/studio-ui/contracts");
  const require = createRequire(import.meta.url);
  const cjsMain = require("@ubeeq/studio-ui");
  const cjsContracts = require("@ubeeq/studio-ui/contracts");

  for (const mod of [esmMain, esmContracts, cjsMain, cjsContracts]) {
    assert.equal(mod.OPENAPI_VERSION, "3.1.0");
    assert.equal(mod.TARGET_PROVIDER_SLUGS.length, 36);
    assert.deepEqual(mod.MANIFEST_PRODUCT_CODES, ["UB", "ES", "NF", "BP", "COMMERCIAL"]);
    assert.equal(mod.JOB_STATES.length, 14);
    assert.equal(mod.REMOTE_STATES.length, 6);
    assert.equal(mod.STEP_OUTCOME_KINDS.length, 7);
    assert.equal(mod.OPENAPI_ENDPOINTS.createPreview.requiresIdempotencyKey, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.approvePreview.requiresIfMatch, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.handleOAuthCallbackGet.requiresNoStore, true);
    assert.equal(mod.OPENAPI_ENDPOINTS.handleOAuthCallbackGet.securityScope, "public_ingress");
  }

  // Verify generated browser contract source has zero Node built-ins or @ubeeq/* imports
  const generatedSrc = readFileSync(resolve(pkgRoot, "src/generated/openapi-types.ts"), "utf8");
  assert.doesNotMatch(generatedSrc, /node:/);
  assert.doesNotMatch(generatedSrc, /@ubeeq\//);
  assert.doesNotMatch(generatedSrc, /\b(?:handler|workerHandler)\b/);
});
