import assert from "node:assert/strict";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml, serializeCanonicalJson, YamlParseError } from "../lib/openapi-yaml.mjs";
import { verifyOpenApiIntegrations } from "../verify-openapi-integrations.mjs";
import { generateOpenApiArtifacts, renderOpenApiTypesTs } from "../generate-openapi-ts.mjs";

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

test("YAML parser fixes: merge key << before override, folded > paragraph breaks, and __proto__ own property", () => {
  // 1. Merge key << placed BEFORE explicit override key does not throw Duplicate key
  const merged = parseYaml(`
base: &b
  k: 1
  keep: "yes"
derived:
  <<: *b
  k: 2
`);
  assert.deepEqual(merged.base, { k: 1, keep: "yes" });
  assert.deepEqual(merged.derived, { k: 2, keep: "yes" });
  assert.throws(() => parseYaml("derived:\n  k: 1\n  k: 2\n"), YamlParseError);

  // 2. Folded block scalar '>' emits single newline for single blank paragraph break
  const folded = parseYaml([
    "block_folded: >",
    "  folded",
    "  line",
    "",
    "  new paragraph",
    "double_break: >",
    "  first",
    "",
    "",
    "  second",
    "indented: >",
    "  a",
    "    indented",
    "  b",
    ""
  ].join("\n"));
  assert.equal(folded.block_folded, "folded line\nnew paragraph\n");
  assert.equal(folded.double_break, "first\n\nsecond\n");
  assert.equal(folded.indented, "a\n  indented\nb\n");

  // 3. __proto__ in block and flow mappings becomes own enumerable property without mutating prototype
  const protoBlock = parseYaml("__proto__:\n  admin: true\na: 1\n");
  assert.equal(Object.getPrototypeOf(protoBlock), Object.prototype);
  assert.equal(Object.hasOwn(protoBlock, "__proto__"), true);
  assert.deepEqual(Object.getOwnPropertyDescriptor(protoBlock, "__proto__")?.value, { admin: true });
  assert.equal(({}).admin, undefined);

  const protoFlow = parseYaml("x: { __proto__: { admin: true }, a: 1 }\n");
  assert.equal(Object.getPrototypeOf(protoFlow.x), Object.prototype);
  assert.equal(Object.hasOwn(protoFlow.x, "__proto__"), true);
  assert.deepEqual(Object.getOwnPropertyDescriptor(protoFlow.x, "__proto__")?.value, { admin: true });
  assert.equal(protoFlow.x.a, 1);
});

test("generate-openapi-ts emits type alias for non-interface object schemas (Record<string, unknown>)", () => {
  const rendered = renderOpenApiTypesTs({
    openapi: "3.1.0",
    info: { title: "Test", version: "0.1.0" },
    paths: {},
    components: {
      schemas: {
        FreeformMap: { type: "object", additionalProperties: true },
        EmptyMap: { type: "object", additionalProperties: false },
        NormalObj: {
          type: "object",
          required: ["id"],
          properties: { id: { type: "string" } }
        }
      }
    }
  });
  assert.match(rendered, /export type FreeformMap = Record<string, unknown>;/);
  assert.match(rendered, /export type EmptyMap = Record<string, never>;/);
  assert.match(rendered, /export interface NormalObj \{/);
  assert.doesNotMatch(rendered, /export interface FreeformMap/);
});

test("negative regression: rejects all 6 OpenAPI validator bypasses and expansion safety leaks", (t) => {
  const writeMutatedSpec = (dir, mutatedSpec) => {
    const json = serializeCanonicalJson(mutatedSpec);
    writeFileSync(join(dir, "openapi/integrations.openapi.json"), json);
    writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), json);
  };

  // BYPASS_TEST_1: Endpoint 429 missing Retry-After and IntegrationError schema
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.paths["/v1/creators/{creatorId}/integrations/operations"].post.responses["429"] = {
      description: "Rate limited without Retry-After header or IntegrationError schema"
    };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /429|IntegrationError|Retry-After/);
  }

  // BYPASS_TEST_1b: Endpoint 429 with IntegrationError schema but missing Retry-After header
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.paths["/v1/creators/{creatorId}/integrations/operations"].post.responses["429"] = {
      description: "Rate limited without Retry-After",
      content: {
        "application/json": {
          schema: { $ref: "#/components/schemas/IntegrationError" }
        }
      }
    };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Retry-After/);
  }

  // BYPASS_TEST_2: Endpoint 400 missing IntegrationError schema
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.paths["/v1/creators/{creatorId}/integrations/operations"].post.responses["400"] = {
      description: "Plain text bad request without IntegrationError"
    };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /IntegrationError|application\/json/);
  }

  // BYPASS_TEST_3: Cache-Control set to public, max-age=3600 on NO_STORE_OPERATIONS
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.paths["/v1/creators/{creatorId}/integrations/connections/{id}"].get.responses["200"].headers["Cache-Control"] = {
      description: "Cacheable!",
      schema: { type: "string", enum: ["public, max-age=3600"] }
    };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /NoStoreHeader|no-store/);
  }

  // BYPASS_TEST_4: createConnection 202 missing Cache-Control while 201 keeps it
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    delete spec.paths["/v1/creators/{creatorId}/integrations/connections"].post.responses["202"].headers["Cache-Control"];
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /202.*Cache-Control/);
  }

  // BYPASS_TEST_5: IntegrationError.properties.retryable corrupted to object
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.IntegrationError.properties.retryable = { type: "object" };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /IntegrationError\.properties\.retryable/);
  }

  // BYPASS_TEST_6: IntegrationError.properties.code deleted while leaving code in required
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    delete spec.components.schemas.IntegrationError.properties.code;
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /IntegrationError\.properties\.code/);
  }

  // BYPASS_TEST_7: TaggedOperationRequest.oneOf vs discriminator.mapping desync (same length, different $ref set)
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.TaggedOperationRequest.oneOf[0] = {
      $ref: "#/components/schemas/CreateApplicationRequest"
    };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /TaggedOperationRequest/);
  }

  // Baseline responseHeaders drift check (e.g. ETag removed from getConnection 200)
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    delete spec.paths["/v1/creators/{creatorId}/integrations/connections/{id}"].get.responses["200"].headers.ETag;
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Baseline drift: response header "ETag"/);
  }

  // BYPASS_TEST_11: checkSafetyText runs on operation-expansion-144.json inside verifyOpenApiIntegrations
  {
    const dir = createTempRepoFixture(t);
    const forbiddenBrand = Buffer.from("ZXZlcnNhbGx5", "base64").toString("utf8");
    const expansion = JSON.parse(readFileSync(join(dir, "migration/fixtures/integrations/operation-expansion-144.json"), "utf8"));
    expansion.notes = `${forbiddenBrand} leak`;
    writeFileSync(
      join(dir, "migration/fixtures/integrations/operation-expansion-144.json"),
      serializeCanonicalJson(expansion)
    );
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /Public boundary violation/);
  }
});

test("p3-access-readiness.md §2 Summary Matrix and NF summary match operation-expansion-144.json 1:1", () => {
  const docText = readFileSync(join(repoRoot, "docs/integrations/p3-access-readiness.md"), "utf8");
  const expansion = JSON.parse(
    readFileSync(join(repoRoot, "migration/fixtures/integrations/operation-expansion-144.json"), "utf8")
  );

  const lines = docText.split("\n");
  const headerIdx = lines.findIndex((line) => line.startsWith("| ID | Provider | Slug |"));
  assert.notEqual(headerIdx, -1, "Missing §2 Summary Matrix header in p3-access-readiness.md");

  const headers = lines[headerIdx].split("|").slice(1, -1).map((c) => c.trim().replace(/`/g, ""));
  const productCols = ["UB", "ES", "NF", "BP"].map((product) => {
    const idx = headers.indexOf(product);
    assert.notEqual(idx, -1, `Missing product column ${product} in p3-access-readiness.md §2 Summary Matrix`);
    return { product, idx };
  });

  const p3Rows = new Map();
  for (let i = headerIdx + 2; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (!line.startsWith("|")) break;
    const cells = line.split("|").slice(1, -1).map((c) => c.trim());
    const idMatch = cells[0].match(/^`(INT-(?:2[5-9]|3[0-2]))`$/);
    assert.ok(idMatch, `Unexpected row in §2 Summary Matrix: ${line}`);
    const providerId = idMatch[1];
    const fits = {};
    for (const { product, idx } of productCols) {
      const fitMatch = cells[idx].match(/^`?(High|Useful|Low|Unrated)\b/);
      assert.ok(fitMatch, `Could not parse Fit rating for ${providerId} ${product} from "${cells[idx]}"`);
      fits[product] = fitMatch[1];
    }
    p3Rows.set(providerId, fits);
  }

  assert.equal(p3Rows.size, 8, "Expected 8 P3 providers (INT-25..INT-32) in p3-access-readiness.md §2 Summary Matrix");
  for (let n = 25; n <= 32; n += 1) {
    const providerId = `INT-${n}`;
    const docFits = p3Rows.get(providerId);
    assert.ok(docFits, `Missing ${providerId} in p3-access-readiness.md`);
    for (const product of ["UB", "ES", "NF", "BP"]) {
      const expRow = expansion.rows.find((r) => r.provider_id === providerId && r.product === product);
      assert.ok(expRow, `Missing ${providerId}-${product} in operation-expansion-144.json`);
      assert.equal(
        docFits[product],
        expRow.fit,
        `Fit mismatch in p3-access-readiness.md for ${providerId} ${product}: doc="${docFits[product]}" vs expansion="${expRow.fit}"`
      );
    }
  }

  assert.match(docText, /`INT-25` is `Fit=High` behind the 5-stage `NF` gate/);
  assert.match(docText, /`INT-26` and `INT-31` are `Fit=Useful` behind the 5-stage `NF` gate/);
});

test("OpenAPI schemas enforce ApprovalRecord applicationId/workId and minLength: 1 on tagged operations", () => {
  const spec = parseYaml(readFileSync(join(repoRoot, "openapi/integrations.openapi.yaml"), "utf8"));
  const schemas = spec.components.schemas;

  assert.equal(schemas.TaggedOperationBase, undefined, "Unreferenced TaggedOperationBase must be removed");

  const approval = schemas.ApprovalRecord;
  assert.ok(approval.required.includes("workId"), "ApprovalRecord must require workId");
  assert.ok(approval.required.includes("applicationId"), "ApprovalRecord must require applicationId");
  assert.equal(approval.properties.workId?.type, "string");
  assert.deepEqual(approval.properties.applicationId?.type, ["string", "null"]);

  for (const [opName, ref] of Object.entries(schemas.TaggedOperationRequest.discriminator.mapping)) {
    const schemaName = ref.replace("#/components/schemas/", "");
    const variant = schemas[schemaName];
    assert.equal(variant.properties.connectionId?.minLength, 1, `${opName}: connectionId must enforce minLength: 1`);
    assert.equal(variant.properties.destinationId?.minLength, 1, `${opName}: destinationId must enforce minLength: 1`);
    if (variant.properties.workId) {
      assert.equal(variant.properties.workId.minLength, 1, `${opName}: workId must enforce minLength: 1`);
    }
    if (variant.properties.workRevision) {
      assert.equal(variant.properties.workRevision.minLength, 1, `${opName}: workRevision must enforce minLength: 1`);
    }
  }
});

test("negative regression: verifyOpenApiIntegrations rejects ProviderCapabilitySummary, ApprovalRecord, tagged-op minLength, and TaggedOperationBase regressions", (t) => {
  const writeMutatedSpec = (dir, mutatedSpec) => {
    const json = serializeCanonicalJson(mutatedSpec);
    writeFileSync(join(dir, "openapi/integrations.openapi.json"), json);
    writeFileSync(join(dir, "openapi/integrations.openapi.yaml"), json);
  };

  // 1a. ProviderCapabilitySummary missing displayName or priority from required, or corrupted property/enum
  for (const field of ["displayName", "priority"]) {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.ProviderCapabilitySummary.required =
      spec.components.schemas.ProviderCapabilitySummary.required.filter((f) => f !== field);
    writeMutatedSpec(dir, spec);
    assert.throws(
      () => verifyOpenApiIntegrations({ repoRoot: dir }),
      new RegExp(`ProviderCapabilitySummary missing required field ${field}`)
    );
  }
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.ProviderCapabilitySummary.properties.displayName = { type: "number" };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /ProviderCapabilitySummary\.properties\.displayName/);
  }
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.ProviderCapabilitySummary.properties.priority = { type: "string" };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /ProviderCapabilitySummary\.properties\.priority/);
  }
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.PriorityTier.enum = ["P1", "P2", "P3"];
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /PriorityTier/);
  }

  // 2. ApprovalRecord missing workId or applicationId, missing workId.minLength, or non-nullable applicationId
  for (const field of ["workId", "applicationId"]) {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.ApprovalRecord.required =
      spec.components.schemas.ApprovalRecord.required.filter((f) => f !== field);
    writeMutatedSpec(dir, spec);
    assert.throws(
      () => verifyOpenApiIntegrations({ repoRoot: dir }),
      new RegExp(`ApprovalRecord missing required field ${field}`)
    );
  }
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    delete spec.components.schemas.ApprovalRecord.properties.workId.minLength;
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /ApprovalRecord\.properties\.workId/);
  }
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.ApprovalRecord.properties.applicationId.type = "string";
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /ApprovalRecord\.properties\.applicationId/);
  }

  // 3. Tagged operation variant (PublishOperationRequest) missing or zero minLength: 1
  for (const prop of ["connectionId", "destinationId", "workId", "workRevision"]) {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    delete spec.components.schemas.PublishOperationRequest.properties[prop].minLength;
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), new RegExp(`publish: ${prop} must enforce minLength: 1`));

    const dirZero = createTempRepoFixture(t);
    const specZero = parseYaml(readFileSync(join(dirZero, "openapi/integrations.openapi.yaml"), "utf8"));
    specZero.components.schemas.PublishOperationRequest.properties[prop].minLength = 0;
    writeMutatedSpec(dirZero, specZero);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dirZero }), new RegExp(`publish: ${prop} must enforce minLength: 1`));
  }

  // 4. Leftover unreferenced TaggedOperationBase schema
  {
    const dir = createTempRepoFixture(t);
    const spec = parseYaml(readFileSync(join(dir, "openapi/integrations.openapi.yaml"), "utf8"));
    spec.components.schemas.TaggedOperationBase = { type: "object", properties: {} };
    writeMutatedSpec(dir, spec);
    assert.throws(() => verifyOpenApiIntegrations({ repoRoot: dir }), /TaggedOperationBase/);
  }
});
