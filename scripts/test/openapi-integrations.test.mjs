import assert from "node:assert/strict";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml, serializeCanonicalJson, YamlParseError } from "../lib/openapi-yaml.mjs";
import { verifyOpenApiIntegrations } from "../verify-openapi-integrations.mjs";
import { generateOpenApiArtifacts } from "../generate-openapi-ts.mjs";

const testDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(testDir, "../..");

const createTempRepoFixture = (t) => {
  const dir = mkdtempSync(join(tmpdir(), "openapi-int-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, "openapi"), { recursive: true });
  mkdirSync(join(dir, "migration/fixtures/integrations"), { recursive: true });
  mkdirSync(join(dir, "packages/integrations/src/generated"), { recursive: true });
  mkdirSync(join(dir, "packages/studio-ui/src/generated"), { recursive: true });

  cpSync(join(repoRoot, "openapi/integrations.openapi.yaml"), join(dir, "openapi/integrations.openapi.yaml"));
  cpSync(join(repoRoot, "openapi/integrations.openapi.json"), join(dir, "openapi/integrations.openapi.json"));
  cpSync(
    join(repoRoot, "migration/fixtures/integrations/openapi-contract-baseline.json"),
    join(dir, "migration/fixtures/integrations/openapi-contract-baseline.json")
  );
  cpSync(
    join(repoRoot, "migration/fixtures/integrations/operation-expansion-144.json"),
    join(dir, "migration/fixtures/integrations/operation-expansion-144.json")
  );
  generateOpenApiArtifacts({ repoRoot: dir, check: false });
  return dir;
};

test("YAML parser parses nested mappings, sequences, flow collections, block scalars, and anchors genuinely", () => {
  const yaml = `
openapi: "3.1.0"
flag: true
count: 42
nothing: ~
items:
- alpha
- name: beta
  tags: [one, "two", 3]
meta: { ok: true, nested: { label: "quoted: colon" } }
notes: |
  line one
  line two
base: &base_obj
  retryable: false
derived:
  <<: *base_obj
  code: "ERR_TEST"
`;
  const parsed = parseYaml(yaml);
  assert.equal(parsed.openapi, "3.1.0");
  assert.equal(parsed.flag, true);
  assert.equal(parsed.count, 42);
  assert.equal(parsed.nothing, null);
  assert.deepEqual(parsed.items, ["alpha", { name: "beta", tags: ["one", "two", 3] }]);
  assert.deepEqual(parsed.meta, { ok: true, nested: { label: "quoted: colon" } });
  assert.equal(parsed.notes, "line one\nline two\n");
  assert.deepEqual(parsed.derived, { retryable: false, code: "ERR_TEST" });
  assert.match(serializeCanonicalJson({ b: 1 }), /\n$/);
});

test("YAML parser rejects duplicate keys, tabs in indentation, and unclosed quotes", () => {
  assert.throws(() => parseYaml("a: 1\na: 2\n"), YamlParseError);
  assert.throws(() => parseYaml("a:\n\tb: 1\n"), YamlParseError);
  assert.throws(() => parseYaml("a: \"unterminated\n"), YamlParseError);
});

test("verifyOpenApiIntegrations and generateOpenApiArtifacts pass on canonical repo", () => {
  const report = verifyOpenApiIntegrations({ repoRoot });
  assert.equal(report.openapi, "3.1.0");
  assert.equal(report.pathsCount, 25);
  assert.equal(report.operationsCount, 36);
  assert.equal(report.providersCount, 36);
  assert.ok(report.taggedOperationsCount >= 22);

  const codegenCheck = generateOpenApiArtifacts({ repoRoot, check: true });
  assert.deepEqual(codegenCheck.drifted, []);
});

test("negative: detects YAML/JSON drift and TS codegen drift", (t) => {
  const dir = createTempRepoFixture(t);
  writeFileSync(join(dir, "packages/studio-ui/src/generated/index.ts"), "// drifted\n");
  assert.throws(() => generateOpenApiArtifacts({ repoRoot: dir, check: true }), /OpenAPI codegen drift detected/);

  const mutatedJson = JSON.parse(readFileSync(join(dir, "openapi/integrations.openapi.json"), "utf8"));
  mutatedJson.info.version = "9.9.9";
  writeFileSync(join(dir, "openapi/integrations.openapi.json"), serializeCanonicalJson(mutatedJson));
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /out of sync/);
});

test("negative: rejects missing Idempotency-Key, missing If-Match, rank 37-65 promotion, forbidden brand, and secret", (t) => {
  const dir = createTempRepoFixture(t);
  const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));

  // 1. Missing Idempotency-Key on mutating endpoint
  const noIdem = structuredClone(spec);
  noIdem.paths["/v1/creators/{creatorId}/integrations/operations"].post.parameters = [
    { $ref: "#/components/parameters/CreatorIdPath" }
  ];
  writeFileSync(join(dir, "openapi/integrations.openapi.json"), serializeCanonicalJson(noIdem));
  // Keep YAML synced via JSON string (valid YAML subset)
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), serializeCanonicalJson(noIdem));
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Idempotency-Key/);

  // 2. Missing If-Match on mutable state endpoint
  const noIfMatch = structuredClone(spec);
  noIfMatch.paths["/v1/creators/{creatorId}/integrations/jobs/{id}/retry"].post.parameters = [
    { $ref: "#/components/parameters/CreatorIdPath" },
    { $ref: "#/components/parameters/ResourceIdPath" },
    { $ref: "#/components/parameters/IdempotencyKeyHeader" }
  ];
  writeFileSync(join(dir, "openapi/integrations.openapi.json"), serializeCanonicalJson(noIfMatch));
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), serializeCanonicalJson(noIfMatch));
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /If-Match/);

  // 3. Promoting rank 37-65 provider into TargetProviderSlug
  const rank37 = structuredClone(spec);
  rank37.components.schemas.TargetProviderSlug.enum.push("beehiiv");
  writeFileSync(join(dir, "openapi/integrations.openapi.json"), serializeCanonicalJson(rank37));
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), serializeCanonicalJson(rank37));
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /TargetProviderSlug/);

  // 4. Forbidden brand string in OpenAPI spec
  const forbiddenBrand = Buffer.from("ZXZlcnNhbGx5", "base64").toString("utf8");
  const brandLeak = `${readFileSync(join(repoRoot, "openapi/integrations.openapi.yaml"), "utf8")}\n# ${forbiddenBrand} leak\n`;
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), brandLeak);
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Public boundary violation/);

  // 5. Secret pattern in OpenAPI spec
  const syntheticSecret = `${"AKIA"}1234567890ABCDEF`;
  const secretLeak = `${readFileSync(join(repoRoot, "openapi/integrations.openapi.yaml"), "utf8")}\n# ${syntheticSecret}\n`;
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), secretLeak);
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Secret pattern matched/);
});

test("negative: detects baseline endpoint removal drift", (t) => {
  const dir = createTempRepoFixture(t);
  const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
  delete spec.paths["/v1/creators/{creatorId}/integrations/receipts/{id}"];
  writeFileSync(join(dir, "openapi/integrations.openapi.json"), serializeCanonicalJson(spec));
  writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), serializeCanonicalJson(spec));
  assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Missing required creator-scoped path/);
});
