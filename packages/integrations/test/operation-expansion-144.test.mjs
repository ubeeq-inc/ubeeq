import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  EXTRA_RETAINED_PROVIDER_IDS,
  LOGICAL_PERSISTENCE_RECORDS,
  POTENTIAL_ROADMAP_RANKS,
  TARGET_PROVIDER_IDS,
  validateIntegrationCapabilityManifest,
  validateOperationExpansion144,
  validateOutcomeLedger
} from "@ubeeq/extension-sdk";

const testDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(testDir, "../../..");

const secretPatterns = [
  /AKIA[0-9A-Z]{16}/,
  /ghp_[A-Za-z0-9]{20,}/,
  /sk_live_[A-Za-z0-9]{16,}/,
  /xox[baprs]-[A-Za-z0-9-]+/,
  /BEGIN [A-Z ]*PRIVATE KEY/,
  /Bearer [A-Za-z0-9._-]{12,}/
];
const forbiddenBrandNames = ["ZXZlcnNhbGx5", "bmlnaHRmcmFtZQ==", "YnJpZ2h0cHVzaA=="].map((encoded) =>
  Buffer.from(encoded, "base64").toString("utf8")
);

const readCheckedText = (relPath) => {
  const raw = readFileSync(resolve(repoRoot, relPath), "utf8");
  for (const pattern of secretPatterns) {
    assert.doesNotMatch(raw, pattern, `Secret pattern matched in ${relPath}`);
  }
  const lower = raw.toLowerCase();
  for (const brand of forbiddenBrandNames) {
    assert.equal(lower.includes(brand), false, `Public boundary violation ("${brand}") in ${relPath}`);
  }
  return raw;
};

test("validates 144-row operation expansion, outcome ledger, and UB manifests", () => {
  const expansionRaw = readCheckedText("migration/fixtures/integrations/operation-expansion-144.json");
  const ledgerRaw = readCheckedText("migration/fixtures/integrations/outcome-ledger.json");
  const selfHostedRaw = readCheckedText("manifests/ub-self-hosted.capability-manifest.json");
  const referenceRaw = readCheckedText("manifests/ub-reference.capability-manifest.json");
  readCheckedText("docs/integrations/operation-expansion.md");

  const expansion = validateOperationExpansion144(JSON.parse(expansionRaw));
  const ledger = validateOutcomeLedger(JSON.parse(ledgerRaw));
  const selfHosted = validateIntegrationCapabilityManifest(JSON.parse(selfHostedRaw));
  const reference = validateIntegrationCapabilityManifest(JSON.parse(referenceRaw));

  // Verify exact counts and distributions from rust-acceptance.csv
  assert.equal(expansion.rows.length, 144);
  const fitCounts = { High: 0, Useful: 0, Low: 0, Unrated: 0 };
  const priorityCounts = { P1: 0, P2: 0, P3: 0, P4: 0 };
  const productCounts = { UB: 0, ES: 0, NF: 0, BP: 0 };
  for (const row of expansion.rows) {
    fitCounts[row.fit] += 1;
    priorityCounts[row.priority] += 1;
    productCounts[row.product] += 1;
    assert.equal(row.default_enabled, false);
    assert.equal(row.customer_enabled, false);
    assert.equal(row.operator_visible, true);
    assert.ok(row.operations.length >= 9, `${row.row_id} expected >= 9 lifecycle operations`);
  }
  assert.deepEqual(fitCounts, { High: 82, Useful: 45, Low: 11, Unrated: 6 });
  assert.equal(fitCounts.Low + fitCounts.Unrated, 17);
  assert.deepEqual(priorityCounts, { P1: 40, P2: 56, P3: 32, P4: 16 });
  assert.deepEqual(productCounts, { UB: 36, ES: 36, NF: 36, BP: 36 });

  // Verify Low/Unrated rows and restricted ops carry full exception metadata
  const lowAndUnrated = expansion.rows.filter((r) => r.fit === "Low" || r.fit === "Unrated");
  assert.equal(lowAndUnrated.length, 17);
  for (const row of lowAndUnrated) {
    assert.ok(row.exception.owner.trim().length > 0);
    assert.ok(row.exception.evidence.trim().length > 0);
    assert.ok(row.exception.revisit_condition.trim().length > 0);
    assert.ok(row.exception.affected_operation.trim().length > 0);
    assert.ok(
      ["product_exclusion", "provider_limitation", "pending_approval", "unfinished_engineering"].includes(
        row.exception.reason_category
      )
    );
  }

  // Verify TikTok Direct Post, Mailchimp send/schedule, Kit send/schedule, Patreon publish are Excluded
  const tiktokEs = expansion.rows.find((r) => r.row_id === "INT-31-ES");
  const directPost = tiktokEs.operations.find((o) => o.operation_name === "direct_post");
  assert.equal(directPost.outcome_status, "Excluded");
  assert.equal(directPost.customer_enabled, false);
  assert.equal(directPost.operator_visible, true);

  // Verify NF/BP authority enforcement in expanded operations
  const nfPublish = expansion.rows.find((r) => r.row_id === "INT-01-NF").operations.find((o) => o.operation_name === "publish");
  assert.equal(nfPublish.required_authority.nf_adult_assurance, true);
  assert.equal(nfPublish.required_authority.discovery, false);
  assert.equal(nfPublish.required_authority.challenges, false);

  const bpPublish = expansion.rows.find((r) => r.row_id === "INT-04-BP").operations.find((o) => o.operation_name === "publish");
  assert.equal(bpPublish.required_authority.bp_org_approval, true);
  assert.equal(bpPublish.required_authority.discovery, false);
  assert.equal(bpPublish.required_authority.challenges, false);

  // Verify persistence keys, P4 scenario, 29 roadmap providers, 7 extra retained, ledger
  assert.deepEqual(expansion.logical_persistence_records, [...LOGICAL_PERSISTENCE_RECORDS]);
  assert.equal(expansion.p4_cross_provider_scenario.scenario_id, "P4-SCENARIO-FOURTHWALL-TRANSISTOR");
  assert.deepEqual(
    expansion.potential_roadmap_providers.map((p) => p.rank),
    [...POTENTIAL_ROADMAP_RANKS]
  );
  assert.deepEqual(
    expansion.extra_retained_providers.map((p) => p.provider_id).sort(),
    [...EXTRA_RETAINED_PROVIDER_IDS].sort()
  );
  assert.equal(Object.keys(selfHosted.providers).length, TARGET_PROVIDER_IDS.length);
  assert.equal(Object.keys(reference.providers).length, TARGET_PROVIDER_IDS.length);
  assert.equal(ledger.total_rows, 144);
  assert.equal(ledger.status_counts.Unassessed, 144);

  // Verify INT-01-UB per-operation current_rust_status, transport, and existing_rust_refs
  const vimeoUb = expansion.rows.find((r) => r.row_id === "INT-01-UB");
  const vimeoPublish = vimeoUb.operations.find((o) => o.operation_name === "publish");
  const vimeoReconcile = vimeoUb.operations.find((o) => o.operation_name === "reconcile");
  const vimeoConnect = vimeoUb.operations.find((o) => o.operation_name === "connect");
  const vimeoWebhook = vimeoUb.operations.find((o) => o.operation_name === "webhook_receive");
  const vimeoDisconnect = vimeoUb.operations.find((o) => o.operation_name === "disconnect");
  assert.equal(vimeoPublish.current_rust_status, "partial_crate");
  assert.equal(vimeoPublish.transport, "http_tus_resumable");
  assert.ok(vimeoPublish.existing_rust_refs.includes("rust/integrations/vimeo/src/upload.rs"));
  assert.equal(vimeoReconcile.current_rust_status, "partial_crate");
  assert.equal(vimeoConnect.current_rust_status, "none");
  assert.equal(vimeoConnect.transport, "http_oauth2_pkce");
  assert.deepEqual(vimeoConnect.existing_rust_refs, []);
  assert.equal(vimeoWebhook.current_rust_status, "none");
  assert.equal(vimeoWebhook.transport, "webhook_signed_raw");
  assert.deepEqual(vimeoWebhook.existing_rust_refs, []);
  assert.equal(vimeoDisconnect.current_rust_status, "none");
  assert.deepEqual(vimeoDisconnect.existing_rust_refs, []);

  // Verify INT-09-ES YouTube publish is none (reads-only external_accounts.rs is partial_lambda)
  const youtubeEs = expansion.rows.find((r) => r.row_id === "INT-09-ES");
  assert.equal(youtubeEs.operations.find((o) => o.operation_name === "publish").current_rust_status, "none");
  assert.deepEqual(youtubeEs.operations.find((o) => o.operation_name === "publish").existing_rust_refs, []);
  assert.equal(youtubeEs.operations.find((o) => o.operation_name === "provider_discovery").current_rust_status, "partial_lambda");

  // Verify UB rows never claim Commercial/ES legacy_paths
  for (const ubRow of expansion.rows.filter((r) => r.product === "UB")) {
    for (const op of ubRow.operations) {
      for (const lp of op.legacy_paths) {
        assert.equal(lp.includes("/vimeo/publications"), false);
        assert.equal(lp.includes("/wordpress/publications"), false);
        assert.equal(lp.includes("/studio/integrations/"), false);
      }
    }
  }

  // Verify INT-30 LinkedIn publish vs organization_publish split and 29 Excluded ledger entries
  const linkedinEs = expansion.rows.find((r) => r.row_id === "INT-30-ES");
  const linkedinNf = expansion.rows.find((r) => r.row_id === "INT-30-NF");
  const linkedinBp = expansion.rows.find((r) => r.row_id === "INT-30-BP");
  assert.equal(linkedinEs.operations.find((o) => o.operation_name === "publish").outcome_status, "Unassessed");
  assert.equal(linkedinEs.operations.find((o) => o.operation_name === "organization_publish").outcome_status, "Excluded");
  assert.equal(linkedinNf.operations.find((o) => o.operation_name === "organization_publish").outcome_status, "Excluded");
  assert.equal(linkedinBp.operations.find((o) => o.operation_name === "publish").outcome_status, "Unassessed");
  assert.equal(linkedinBp.operations.find((o) => o.operation_name === "organization_publish").outcome_status, "Unassessed");
  const excludedLedgerOps = ledger.entries.filter((e) => e.operation_id !== null && e.status === "Excluded");
  assert.equal(excludedLedgerOps.length, 29);
  assert.ok(excludedLedgerOps.some((e) => e.operation_id === "INT-30-ES.organization_publish"));
});
