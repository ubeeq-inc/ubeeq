import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  CAPABILITY_MANIFEST_SCHEMA_VERSION,
  validateIntegrationCapabilityManifest,
  validateOperationExpansion144,
  validateOutcomeLedger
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

  // Verify bunny and fanvue are not applicable to UB product manifests
  for (const manifest of [selfHosted, reference]) {
    const byExtraId = new Map(manifest.extra_retained_providers.map((entry) => [entry.provider_id, entry]));
    assert.equal(byExtraId.get("bunny").applicable_to_product, false);
    assert.equal(byExtraId.get("fanvue").applicable_to_product, false);
    for (const ubApplicableId of ["reddit", "whatsapp", "paypal", "website-hosting", "ubeeq-compatible"]) {
      assert.equal(byExtraId.get(ubApplicableId).applicable_to_product, true);
    }
  }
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

  // 9. slotting a rank 37-65 Potential roadmap platform under INT-xx is rejected
  const slottedPotential = structuredClone(base);
  slottedPotential.providers.vimeo.platform = "Google Photos";
  assert.throws(
    () => validateIntegrationCapabilityManifest(slottedPotential),
    /cannot slot Potential roadmap platform/
  );

  // 10. mismatched canonical platform for INT-xx is rejected
  const mismatchedPlatform = structuredClone(base);
  mismatchedPlatform.providers.vimeo.platform = "wordpress";
  assert.throws(
    () => validateIntegrationCapabilityManifest(mismatchedPlatform),
    /does not match canonical target/
  );
});

test("rejects operation expansion roadmap tampering and outcome ledger arithmetic/uniqueness drift", () => {
  const expansion = loadManifest("migration/fixtures/integrations/operation-expansion-144.json");
  const ledger = loadManifest("migration/fixtures/integrations/outcome-ledger.json");

  assert.doesNotThrow(() => validateOperationExpansion144(expansion));
  assert.doesNotThrow(() => validateOutcomeLedger(ledger));

  // Reject promoted_to_target=true in operation expansion
  const promotedExpansion = structuredClone(expansion);
  promotedExpansion.potential_roadmap_providers[0].promoted_to_target = true;
  assert.throws(
    () => validateOperationExpansion144(promotedExpansion),
    /promoted_to_target=false/
  );

  // Reject non-contiguous roadmap rank in operation expansion
  const badRankExpansion = structuredClone(expansion);
  badRankExpansion.potential_roadmap_providers[0].rank = 38;
  assert.throws(
    () => validateOperationExpansion144(badRankExpansion),
    /duplicate roadmap rank/
  );

  // Reject invalid bucket in operation expansion
  const badBucketExpansion = structuredClone(expansion);
  badBucketExpansion.potential_roadmap_providers[0].bucket = "Promote";
  assert.throws(
    () => validateOperationExpansion144(badBucketExpansion),
    /invalid bucket/
  );

  // Reject duplicate row_id across the 144 row-level rollups in outcome ledger
  const dupLedger = structuredClone(ledger);
  dupLedger.entries[1].row_id = dupLedger.entries[0].row_id;
  assert.throws(
    () => validateOutcomeLedger(dupLedger),
    /Invalid or duplicate row_id/
  );

  // Reject corrupted status_counts arithmetic in outcome ledger
  const badCountsLedger = structuredClone(ledger);
  badCountsLedger.status_counts.Unassessed = 999;
  assert.throws(
    () => validateOutcomeLedger(badCountsLedger),
    /does not match tallied row-level count/
  );

  // Reject Blocked entry with empty blocker
  const badBlockedLedger = structuredClone(ledger);
  badBlockedLedger.entries.push({
    ...badBlockedLedger.entries[0],
    ledger_entry_id: "INT-01-UB.test_blocked",
    operation_id: "INT-01-UB.test_blocked",
    status: "Blocked",
    blocker: ""
  });
  assert.throws(
    () => validateOutcomeLedger(badBlockedLedger),
    /Blocked entry requires a non-empty blocker/
  );

  // Reject Excluded entry with empty decision_ref
  const badExcludedLedger = structuredClone(ledger);
  const excludedIdx = badExcludedLedger.entries.findIndex((e) => e.status === "Excluded");
  assert.ok(excludedIdx >= 0);
  badExcludedLedger.entries[excludedIdx].decision_ref = "   ";
  assert.throws(
    () => validateOutcomeLedger(badExcludedLedger),
    /Excluded entry requires a non-empty decision_ref/
  );
});
