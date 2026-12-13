import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  CAPABILITY_MANIFEST_SCHEMA_VERSION,
  validateIntegrationCapabilityManifest
} from "../dist/index.js";

const testDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(testDir, "../../..");

const loadManifest = (relPath) =>
  JSON.parse(readFileSync(resolve(repoRoot, relPath), "utf8"));

test("validates UB self-hosted and reference capability manifests", () => {
  const selfHosted = loadManifest("manifests/ub-self-hosted.capability-manifest.json");
  const reference = loadManifest("manifests/ub-reference.capability-manifest.json");

  assert.equal(selfHosted.schema_version, CAPABILITY_MANIFEST_SCHEMA_VERSION);
  assert.equal(selfHosted.billing_independent, true);
  assert.equal(selfHosted.defaultNewOperationState, "off");
  assert.doesNotThrow(() => validateIntegrationCapabilityManifest(selfHosted));
  assert.doesNotThrow(() => validateIntegrationCapabilityManifest(reference));
});

test("rejects manifests violating default-off, qualification evidence, exception, or roadmap invariants", () => {
  const base = loadManifest("manifests/ub-self-hosted.capability-manifest.json");

  // 1. defaultNewOperationState must be "off"
  assert.throws(
    () => validateIntegrationCapabilityManifest({ ...base, defaultNewOperationState: "on" }),
    /defaultNewOperationState must be "off"/
  );

  // 2. customer_enabled=true without qualified status & evidence is rejected
  const badEnable = structuredClone(base);
  badEnable.providers.vimeo.operations.publish.customer_enabled = true;
  assert.throws(
    () => validateIntegrationCapabilityManifest(badEnable),
    /cannot have enabled\/customer_enabled=true without qualified status/
  );

  // 3. operator_visible=false is rejected
  const badHidden = structuredClone(base);
  badHidden.providers.tiktok.operations.direct_post.operator_visible = false;
  assert.throws(
    () => validateIntegrationCapabilityManifest(badHidden),
    /operator_visible must be true/
  );

  // 4. missing exception metadata on Excluded/Unrated operation is rejected
  const badException = structuredClone(base);
  delete badException.providers.fourthwall.exception;
  delete badException.providers.fourthwall.operations.connect.exception;
  assert.throws(
    () => validateIntegrationCapabilityManifest(badException),
    /missing required exception metadata/
  );

  // 5. missing target provider (< 36) is rejected
  const missingProvider = structuredClone(base);
  delete missingProvider.providers.transistor;
  assert.throws(
    () => validateIntegrationCapabilityManifest(missingProvider),
    /missing target provider INT-36/
  );

  // 6. promoting a Potential roadmap provider is rejected
  const promotedRoadmap = structuredClone(base);
  promotedRoadmap.potential_roadmap_providers[0].promoted_to_target = true;
  assert.throws(
    () => validateIntegrationCapabilityManifest(promotedRoadmap),
    /promoted_to_target=false/
  );

  // 7. missing extra retained provider is rejected
  const missingExtra = structuredClone(base);
  missingExtra.extra_retained_providers = missingExtra.extra_retained_providers.slice(0, 6);
  assert.throws(
    () => validateIntegrationCapabilityManifest(missingExtra),
    /missing extra_retained provider/
  );

  // 8. self-hosted UB must stay independent of commercial billing
  assert.throws(
    () => validateIntegrationCapabilityManifest({ ...base, billing_independent: false }),
    /billing_independent: true/
  );
});
