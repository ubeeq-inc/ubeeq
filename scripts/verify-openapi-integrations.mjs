import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseYaml } from "./lib/openapi-yaml.mjs";

const DEFAULT_ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));

const SECRET_PATTERNS = [
  /AKIA[0-9A-Z]{16}/,
  /ghp_[A-Za-z0-9]{20,}/,
  /sk_live_[A-Za-z0-9]{16,}/,
  /xox[baprs]-[A-Za-z0-9-]+/,
  /BEGIN [A-Z ]*PRIVATE KEY/,
  /Bearer [A-Za-z0-9._-]{12,}/
];

const FORBIDDEN_BRAND_NAMES = ["ZXZlcnNhbGx5", "bmlnaHRmcmFtZQ==", "YnJpZ2h0cHVzaA=="].map((encoded) =>
  Buffer.from(encoded, "base64").toString("utf8")
);

export const EXPECTED_JOB_STATES = [
  "prepared",
  "awaiting_approval",
  "scheduled",
  "queued",
  "running",
  "verifying",
  "succeeded",
  "retry_wait",
  "requires_action",
  "uncertain",
  "cancel_requested",
  "cancelled",
  "failed",
  "handed_off"
];

export const EXPECTED_REMOTE_STATES = [
  "draft",
  "processing",
  "private",
  "public",
  "withdrawn",
  "unknown"
];

export const EXPECTED_STEP_OUTCOMES = [
  "completed_with_receipt",
  "continue_with_checkpoint",
  "retry_after",
  "reconnect_required",
  "policy_blocked",
  "uncertain_outcome",
  "terminal_failure"
];

export const EXPECTED_PRIORITY_TIERS = ["P1", "P2", "P3", "P4"];

export const REQUIRED_CREATOR_ROUTES = {
  "/v1/creators/{creatorId}/integrations/providers": ["get"],
  "/v1/creators/{creatorId}/integrations/providers/{provider}": ["get"],
  "/v1/creators/{creatorId}/integrations/applications": ["get", "post"],
  "/v1/creators/{creatorId}/integrations/applications/{id}": ["get", "patch", "delete"],
  "/v1/creators/{creatorId}/integrations/applications/{id}/rotate": ["post"],
  "/v1/creators/{creatorId}/integrations/connections": ["get", "post"],
  "/v1/creators/{creatorId}/integrations/connections/{id}": ["get", "patch", "delete"],
  "/v1/creators/{creatorId}/integrations/connections/{id}/reauthorize": ["post"],
  "/v1/creators/{creatorId}/integrations/connections/{id}/destinations": ["get"],
  "/v1/creators/{creatorId}/integrations/connections/{id}/inventories": ["get", "post"],
  "/v1/creators/{creatorId}/integrations/inventories/{id}/items": ["get"],
  "/v1/creators/{creatorId}/integrations/imports": ["post"],
  "/v1/creators/{creatorId}/integrations/previews": ["post"],
  "/v1/creators/{creatorId}/integrations/previews/{id}": ["get", "patch"],
  "/v1/creators/{creatorId}/integrations/previews/{id}/approvals": ["post"],
  "/v1/creators/{creatorId}/integrations/operations": ["get", "post"],
  "/v1/creators/{creatorId}/integrations/jobs": ["get"],
  "/v1/creators/{creatorId}/integrations/jobs/{id}": ["get"],
  "/v1/creators/{creatorId}/integrations/jobs/{id}/cancel": ["post"],
  "/v1/creators/{creatorId}/integrations/jobs/{id}/reconcile": ["post"],
  "/v1/creators/{creatorId}/integrations/jobs/{id}/retry": ["post"],
  "/v1/creators/{creatorId}/integrations/receipts/{id}": ["get"],
  "/v1/creators/{creatorId}/integrations/connections/{id}/activity": ["get"]
};

export const REQUIRED_PUBLIC_INGRESS_ROUTES = {
  "/oauth/integrations/{provider}/callback": ["get", "post"],
  "/webhooks/{provider}": ["get", "post"]
};

const MUTATING_METHODS = new Set(["post", "patch", "delete"]);

const IF_MATCH_REQUIRED_OPERATIONS = new Set([
  "updateApplication",
  "deleteApplication",
  "rotateApplication",
  "updateConnection",
  "disconnectConnection",
  "reauthorizeConnection",
  "updatePreview",
  "approvePreview",
  "cancelJob",
  "reconcileJob",
  "retryJob"
]);

const NO_STORE_OPERATIONS = new Set([
  "listApplications",
  "createApplication",
  "getApplication",
  "updateApplication",
  "rotateApplication",
  "createConnection",
  "getConnection",
  "updateConnection",
  "reauthorizeConnection",
  "handleOAuthCallbackGet",
  "handleOAuthCallbackPost"
]);

const VISIBILITY_EXPLICIT_OPS = new Set([
  "create",
  "draft",
  "publish",
  "schedule",
  "update",
  "remote_update",
  "handoff",
  "organization_publish",
  "newsletter_send",
  "direct_post",
  "schedule_or_send_broadcast",
  "campaign_send_or_schedule"
]);

const EXISTING_OUTPUT_MUTATION_OPS = new Set([
  "update",
  "remote_update",
  "withdraw",
  "delete",
  "remote_delete"
]);

const resolveJsonPointer = (root, ref, trail = new Set()) => {
  if (typeof ref !== "string" || !ref.startsWith("#/")) {
    throw new Error(`Invalid or external $ref "${String(ref)}": offline self-contained #/ refs required.`);
  }
  if (trail.has(ref)) {
    throw new Error(`Cyclic $ref detected: ${ref}`);
  }
  const parts = ref.slice(2).split("/").map((p) => p.replace(/~1/g, "/").replace(/~0/g, "~"));
  let cur = root;
  for (const part of parts) {
    if (!cur || typeof cur !== "object" || !Object.hasOwn(cur, part)) {
      throw new Error(`Unresolved $ref "${ref}" (missing segment "${part}")`);
    }
    cur = cur[part];
  }
  if (cur && typeof cur === "object" && typeof cur.$ref === "string") {
    return resolveJsonPointer(root, cur.$ref, new Set([...trail, ref]));
  }
  return cur;
};

const validateAllRefs = (root, node) => {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const item of node) validateAllRefs(root, item);
    return;
  }
  if (typeof node.$ref === "string") {
    resolveJsonPointer(root, node.$ref);
  }
  for (const value of Object.values(node)) {
    validateAllRefs(root, value);
  }
};

const resolveNode = (root, node) => (node && typeof node === "object" && typeof node.$ref === "string"
  ? resolveJsonPointer(root, node.$ref)
  : node);

const assertNoStoreHeader = (spec, op, status) => {
  const resp = resolveNode(spec, op.responses?.[status]);
  const rawHeader = resp?.headers?.["Cache-Control"];
  assert.ok(rawHeader, `${op.operationId}: ${status} auth/credential response must declare Cache-Control: no-store`);
  const resolvedHeader = resolveNode(spec, rawHeader);
  const isCanonicalRef = rawHeader.$ref === "#/components/headers/NoStoreHeader";
  const enumVals = resolvedHeader?.schema?.enum;
  const specifiesNoStore =
    (Array.isArray(enumVals) && enumVals.length === 1 && enumVals[0] === "no-store") ||
    resolvedHeader?.schema?.const === "no-store";
  assert.ok(
    isCanonicalRef || specifiesNoStore,
    `${op.operationId}: ${status} Cache-Control header must resolve to #/components/headers/NoStoreHeader or enforce "no-store"`
  );
};

const assertErrorResponse = (spec, op, errCode, { required = false } = {}) => {
  const rawResp = op.responses?.[errCode];
  if (!rawResp) {
    if (required) {
      assert.fail(`${op.operationId}: must declare ${errCode} IntegrationError response`);
    }
    return;
  }
  const resp = resolveNode(spec, rawResp);
  const schemaNode = resp?.content?.["application/json"]?.schema;
  assert.ok(schemaNode, `${op.operationId}: ${errCode} response must declare application/json schema`);
  const resolvedSchema = resolveNode(spec, schemaNode);
  assert.ok(
    schemaNode.$ref === "#/components/schemas/IntegrationError" ||
      resolvedSchema === spec.components.schemas.IntegrationError,
    `${op.operationId}: ${errCode} response schema must resolve to #/components/schemas/IntegrationError`
  );
  if (errCode === "429") {
    const retryAfter = resp?.headers?.["Retry-After"];
    assert.ok(retryAfter, `${op.operationId}: 429 response must declare Retry-After header`);
    const resolvedRetryAfter = resolveNode(spec, retryAfter);
    assert.ok(
      resolvedRetryAfter && resolvedRetryAfter.schema,
      `${op.operationId}: 429 Retry-After header must resolve to a valid header definition`
    );
  }
};

const normalizeBrandKey = (value) => String(value).toLowerCase().replace(/[^a-z0-9]+/g, "");

const checkSafetyText = (rawText, label) => {
  for (const pattern of SECRET_PATTERNS) {
    assert.doesNotMatch(rawText, pattern, `Secret pattern matched in ${label}`);
  }
  const lower = rawText.toLowerCase();
  for (const brand of FORBIDDEN_BRAND_NAMES) {
    assert.equal(lower.includes(brand), false, `Public boundary violation ("${brand}") in ${label}`);
  }
};

export function extractContractSnapshot(spec) {
  const schemas = spec.components?.schemas ?? {};
  const endpoints = {};
  for (const pathKey of Object.keys(spec.paths ?? {}).sort()) {
    const pathItem = spec.paths[pathKey];
    for (const method of ["get", "post", "put", "patch", "delete"]) {
      const op = pathItem?.[method];
      if (!op) continue;
      const params = (op.parameters ?? []).map((p) => resolveNode(spec, p));
      const requiredHeaders = params
        .filter((p) => p.in === "header" && p.required === true)
        .map((p) => p.name)
        .sort();
      const statusCodes = Object.keys(op.responses ?? {}).sort();
      const responseHeaders = {};
      for (const status of statusCodes) {
        const resp = resolveNode(spec, op.responses[status]);
        const hdrs = Object.keys(resp?.headers ?? {}).sort();
        if (hdrs.length > 0) {
          responseHeaders[status] = hdrs;
        }
      }
      const isPublic = Array.isArray(op.security) && op.security.length === 0;
      endpoints[`${method.toUpperCase()} ${pathKey}`] = {
        operationId: op.operationId,
        securityScope: isPublic ? "public_ingress" : "creator_scoped",
        requiredHeaders,
        statusCodes,
        responseHeaders
      };
    }
  }

  const taggedDiscriminator = schemas.TaggedOperationRequest?.discriminator?.mapping ?? {};
  const taggedOperations = {};
  for (const opName of Object.keys(taggedDiscriminator).sort()) {
    const schema = resolveJsonPointer(spec, taggedDiscriminator[opName]);
    taggedOperations[opName] = {
      required: [...(schema.required ?? [])].sort()
    };
  }

  return {
    schemaVersion: 1,
    openapiVersion: spec.openapi,
    targetProviderSlugs: [...(schemas.TargetProviderSlug?.enum ?? [])],
    jobStates: [...(schemas.JobState?.enum ?? [])],
    remoteStates: [...(schemas.RemoteState?.enum ?? [])],
    stepOutcomes: [...(schemas.StepOutcomeKind?.enum ?? [])],
    errorEnvelopeRequiredFields: [...(schemas.IntegrationError?.required ?? [])],
    taggedOperations,
    endpoints
  };
}

export function verifyOpenApiIntegrations({
  repoRoot = DEFAULT_ROOT,
  yamlRelPath = "openapi/integrations.openapi.yaml",
  jsonRelPath = "openapi/integrations.openapi.json",
  baselineRelPath = "migration/fixtures/integrations/openapi-contract-baseline.json",
  expansionRelPath = "migration/fixtures/integrations/operation-expansion-144.json"
} = {}) {
  const yamlText = readFileSync(resolve(repoRoot, yamlRelPath), "utf8");
  checkSafetyText(yamlText, yamlRelPath);
  const spec = parseYaml(yamlText);

  const jsonText = readFileSync(resolve(repoRoot, jsonRelPath), "utf8");
  checkSafetyText(jsonText, jsonRelPath);
  const jsonSpec = JSON.parse(jsonText);
  assert.deepStrictEqual(jsonSpec, spec, `${jsonRelPath} is out of sync with ${yamlRelPath}`);

  // 1. OpenAPI 3.1 structure and $ref validation
  assert.equal(spec.openapi, "3.1.0", "openapi version must be 3.1.0");
  assert.equal(spec.jsonSchemaDialect, "https://spec.json-schema.org/draft/2020-12/schema");
  assert.ok(spec.info?.title && spec.info?.version, "info.title and info.version are required");
  assert.ok(spec.paths && typeof spec.paths === "object", "paths object is required");
  assert.ok(spec.components?.schemas && typeof spec.components.schemas === "object", "components.schemas is required");
  validateAllRefs(spec, spec);

  // 2. Error envelope & shared error responses
  const schemas = spec.components.schemas;
  const errSchema = schemas.IntegrationError;
  assert.ok(errSchema, "IntegrationError schema is required");
  assert.equal(errSchema.additionalProperties, false, "IntegrationError must disallow unknown fields");
  assert.deepEqual(
    [...errSchema.required].sort(),
    ["code", "message", "nextAction", "requestId", "retryable"]
  );
  assert.equal(errSchema.properties?.code?.type, "string", "IntegrationError.properties.code must have type \"string\"");
  assert.equal(errSchema.properties?.message?.type, "string", "IntegrationError.properties.message must have type \"string\"");
  assert.equal(errSchema.properties?.retryable?.type, "boolean", "IntegrationError.properties.retryable must have type \"boolean\"");
  assert.equal(errSchema.properties?.requestId?.type, "string", "IntegrationError.properties.requestId must have type \"string\"");
  assert.ok(
    Array.isArray(errSchema.properties?.nextAction?.type) &&
      errSchema.properties.nextAction.type.includes("string") &&
      errSchema.properties.nextAction.type.includes("null") &&
      errSchema.properties.nextAction.type.length === 2,
    "IntegrationError.properties.nextAction must have type [\"string\", \"null\"]"
  );

  const tooMany = spec.components.responses?.TooManyRequests;
  assert.ok(tooMany?.headers?.["Retry-After"], "429 TooManyRequests must declare Retry-After header");
  const noStoreHeader = spec.components.headers?.NoStoreHeader;
  assert.ok(noStoreHeader, "components.headers.NoStoreHeader is required");
  assert.deepEqual(noStoreHeader.schema?.enum, ["no-store"], "NoStoreHeader must enforce enum [\"no-store\"]");

  // 3. Enums and R5 ranks 37-65 exclusion
  const expansionText = readFileSync(resolve(repoRoot, expansionRelPath), "utf8");
  checkSafetyText(expansionText, expansionRelPath);
  const expansion = JSON.parse(expansionText);
  const expectedSlugs = [...new Set(expansion.rows.map((r) => r.provider_slug))];
  assert.equal(expectedSlugs.length, 36, "Expected 36 canonical provider slugs in operation-expansion-144.json");
  assert.deepEqual(schemas.TargetProviderSlug?.enum, expectedSlugs, "TargetProviderSlug enum must match 36 canonical slugs");

  const potentialKeys = new Set(
    (expansion.potential_roadmap_providers ?? []).map((p) => normalizeBrandKey(p.platform))
  );
  assert.equal(potentialKeys.size, 29, "Expected 29 potential roadmap platforms (ranks 37-65)");
  for (const slug of schemas.TargetProviderSlug.enum) {
    assert.equal(
      potentialKeys.has(normalizeBrandKey(slug)),
      false,
      `R5 violation: rank 37-65 potential platform "${slug}" promoted into TargetProviderSlug`
    );
  }

  assert.deepEqual(schemas.PriorityTier?.enum, EXPECTED_PRIORITY_TIERS, "PriorityTier enum must match P1..P4");
  assert.deepEqual(schemas.JobState?.enum, EXPECTED_JOB_STATES, "JobState enum must match 14 states");
  assert.deepEqual(schemas.RemoteState?.enum, EXPECTED_REMOTE_STATES, "RemoteState enum must match 6 states");
  assert.deepEqual(schemas.StepOutcomeKind?.enum, EXPECTED_STEP_OUTCOMES, "StepOutcomeKind enum must match 7 outcomes");

  // 4. Unified /providers capability manifest DTO (M1b Caveat #1)
  const providerSummary = schemas.ProviderCapabilitySummary;
  assert.ok(providerSummary, "ProviderCapabilitySummary schema required");
  for (const field of [
    "providerId", "provider", "displayName", "priority", "productCode", "fit",
    "availability", "ownerModel", "registrationModes", "planEligibility",
    "featureGates", "limits", "acceptedMedia", "audiences", "readiness",
    "reasonCodes", "operations", "operatorDiagnostics"
  ]) {
    assert.ok(providerSummary.required.includes(field), `ProviderCapabilitySummary missing required field ${field}`);
  }
  assert.equal(
    providerSummary.properties?.displayName?.type,
    "string",
    "ProviderCapabilitySummary.properties.displayName must have type \"string\""
  );
  assert.equal(
    providerSummary.properties?.priority?.$ref,
    "#/components/schemas/PriorityTier",
    "ProviderCapabilitySummary.properties.priority must ref #/components/schemas/PriorityTier"
  );
  assert.deepEqual(schemas.ManifestProductCode?.enum, ["UB", "ES", "NF", "BP", "COMMERCIAL"]);

  // 4b. ApprovalRecord binding contract
  const approval = schemas.ApprovalRecord;
  assert.ok(approval, "ApprovalRecord schema required");
  assert.equal(approval.additionalProperties, false, "ApprovalRecord must disallow unknown fields");
  for (const field of [
    "id", "previewId", "digest", "organizationId", "workId", "workRevision",
    "applicationId", "destinationId", "audience", "approvedBy", "approvedAt"
  ]) {
    assert.ok(approval.required.includes(field), `ApprovalRecord missing required field ${field}`);
  }
  assert.equal(approval.properties?.workId?.type, "string", "ApprovalRecord.properties.workId must have type \"string\"");
  assert.equal(approval.properties?.workId?.minLength, 1, "ApprovalRecord.properties.workId must enforce minLength: 1");
  assert.deepEqual(
    approval.properties?.applicationId?.type,
    ["string", "null"],
    "ApprovalRecord.properties.applicationId must have type [\"string\", \"null\"]"
  );

  // 5. TaggedOperationRequest invariants
  assert.equal(schemas.TaggedOperationBase, undefined, "Unreferenced TaggedOperationBase must be removed");
  const tagged = schemas.TaggedOperationRequest;
  assert.ok(Array.isArray(tagged?.oneOf) && tagged.oneOf.length >= 20, "TaggedOperationRequest must define oneOf variants");
  assert.equal(tagged.discriminator?.propertyName, "operation");
  const mapping = tagged.discriminator?.mapping ?? {};
  const oneOfRefs = tagged.oneOf.map((entry) => entry?.$ref);
  assert.ok(oneOfRefs.every((r) => typeof r === "string"), "Every TaggedOperationRequest.oneOf entry must be a $ref");
  const oneOfRefSet = new Set(oneOfRefs);
  assert.equal(oneOfRefSet.size, oneOfRefs.length, "TaggedOperationRequest.oneOf must not contain duplicate $refs");
  const mappingRefs = Object.values(mapping);
  const mappingRefSet = new Set(mappingRefs);
  assert.equal(mappingRefSet.size, mappingRefs.length, "TaggedOperationRequest.discriminator.mapping must not map duplicate $refs");
  assert.equal(oneOfRefSet.size, mappingRefSet.size, "TaggedOperationRequest.oneOf and discriminator.mapping sizes must match");
  for (const ref of oneOfRefSet) {
    assert.ok(mappingRefSet.has(ref), `TaggedOperationRequest.oneOf variant "${ref}" is missing from discriminator.mapping`);
  }
  for (const ref of mappingRefSet) {
    assert.ok(oneOfRefSet.has(ref), `TaggedOperationRequest.discriminator.mapping target "${ref}" is missing from oneOf`);
  }

  for (const [opName, ref] of Object.entries(mapping)) {
    const variant = resolveJsonPointer(spec, ref);
    assert.equal(variant.additionalProperties, false, `${opName}: additionalProperties must be false`);
    assert.deepEqual(variant.properties?.schemaVersion?.enum, ["1"], `${opName}: schemaVersion must be pinned to "1"`);
    assert.deepEqual(variant.properties?.operation?.enum, [opName], `${opName}: operation discriminator enum mismatch`);
    assert.equal(variant.properties?.connectionId?.minLength, 1, `${opName}: connectionId must enforce minLength: 1`);
    assert.equal(variant.properties?.destinationId?.minLength, 1, `${opName}: destinationId must enforce minLength: 1`);
    if (variant.properties?.workId) {
      assert.equal(variant.properties.workId.minLength, 1, `${opName}: workId must enforce minLength: 1`);
    }
    if (variant.properties?.workRevision) {
      assert.equal(variant.properties.workRevision.minLength, 1, `${opName}: workRevision must enforce minLength: 1`);
    }
    if (VISIBILITY_EXPLICIT_OPS.has(opName)) {
      for (const explicitField of ["visibility", "notify", "subscriberEmail"]) {
        assert.ok(
          variant.required.includes(explicitField),
          `${opName}: must require explicit "${explicitField}" (never inferred from omitted field)`
        );
      }
    }
    if (EXISTING_OUTPUT_MUTATION_OPS.has(opName)) {
      for (const mutationField of ["remoteReceiptId", "expectedRemoteVersion"]) {
        assert.ok(
          variant.required.includes(mutationField),
          `${opName}: mutation of existing remote output must require "${mutationField}"`
        );
      }
    }
  }

  // 6. Routes, HTTP methods, security boundaries, and required headers
  const seenOperationIds = new Set();
  for (const [pathKey, methods] of Object.entries(REQUIRED_CREATOR_ROUTES)) {
    const pathItem = spec.paths[pathKey];
    assert.ok(pathItem, `Missing required creator-scoped path: ${pathKey}`);
    for (const method of methods) {
      const op = pathItem[method];
      assert.ok(op, `Missing ${method.toUpperCase()} on ${pathKey}`);
      assert.ok(op.operationId && !seenOperationIds.has(op.operationId), `Duplicate or missing operationId on ${method} ${pathKey}`);
      seenOperationIds.add(op.operationId);

      const resolvedParams = (op.parameters ?? []).map((p) => resolveNode(spec, p));
      if (MUTATING_METHODS.has(method)) {
        const idem = resolvedParams.find((p) => p.in === "header" && p.name === "Idempotency-Key");
        assert.ok(idem && idem.required === true, `${op.operationId}: mutating creator endpoint must require Idempotency-Key header`);
        assert.ok(op.responses?.["409"], `${op.operationId}: must document 409 Conflict for Idempotency-Key mismatch`);
      }
      if (IF_MATCH_REQUIRED_OPERATIONS.has(op.operationId)) {
        const ifMatch = resolvedParams.find((p) => p.in === "header" && p.name === "If-Match");
        assert.ok(ifMatch && ifMatch.required === true, `${op.operationId}: mutable state endpoint must require If-Match header`);
      }
      for (const status of ["201", "202"]) {
        if (op.responses?.[status]) {
          const resp = resolveNode(spec, op.responses[status]);
          assert.ok(resp.headers?.Location, `${op.operationId}: ${status} response must include Location header`);
        }
      }
      if (NO_STORE_OPERATIONS.has(op.operationId)) {
        const okStatuses = ["200", "201", "202"].filter((s) => op.responses?.[s]);
        assert.ok(okStatuses.length > 0, `${op.operationId}: NO_STORE_OPERATIONS must declare at least one 200/201/202 response`);
        for (const status of okStatuses) {
          assertNoStoreHeader(spec, op, status);
        }
      }
      for (const errCode of ["400", "401", "403", "429", "503"]) {
        assertErrorResponse(spec, op, errCode, { required: true });
      }
      for (const optErrCode of ["404", "409", "422"]) {
        assertErrorResponse(spec, op, optErrCode, { required: false });
      }
    }
  }

  for (const [pathKey, methods] of Object.entries(REQUIRED_PUBLIC_INGRESS_ROUTES)) {
    const pathItem = spec.paths[pathKey];
    assert.ok(pathItem, `Missing required public ingress path: ${pathKey}`);
    for (const method of methods) {
      const op = pathItem[method];
      assert.ok(op, `Missing ${method.toUpperCase()} on public ingress ${pathKey}`);
      assert.ok(op.operationId && !seenOperationIds.has(op.operationId), `Duplicate or missing operationId on ${method} ${pathKey}`);
      seenOperationIds.add(op.operationId);
      assert.deepEqual(op.security, [], `${op.operationId}: public ingress must declare security: []`);
      if (NO_STORE_OPERATIONS.has(op.operationId)) {
        const redirectStatuses = ["302", "303"].filter((s) => op.responses?.[s]);
        assert.ok(redirectStatuses.length > 0, `${op.operationId}: callback must declare 302/303 redirect`);
        for (const status of redirectStatuses) {
          const resp = resolveNode(spec, op.responses[status]);
          assert.ok(resp?.headers?.Location, `${op.operationId}: ${status} redirect must declare Location header`);
          assertNoStoreHeader(spec, op, status);
        }
      }
      for (const errCode of ["400", "401", "403", "429", "503"]) {
        assertErrorResponse(spec, op, errCode, { required: true });
      }
      for (const optErrCode of ["404", "409", "422"]) {
        assertErrorResponse(spec, op, optErrCode, { required: false });
      }
    }
  }

  const webhookPost = spec.paths["/webhooks/{provider}"]?.post;
  for (const mediaType of ["application/octet-stream", "application/json", "application/x-www-form-urlencoded"]) {
    assert.ok(
      webhookPost?.requestBody?.content?.[mediaType],
      `POST /webhooks/{provider} must accept ${mediaType}`
    );
  }
  assert.ok(
    spec.paths["/webhooks/{provider}"]?.get?.responses?.["200"]?.content?.["text/plain"],
    "GET /webhooks/{provider} must return 200 text/plain challenge echo"
  );

  // 7. Cross-check against operation-expansion-144.json
  const slugSet = new Set(schemas.TargetProviderSlug.enum);
  for (const row of expansion.rows) {
    for (const op of row.operations) {
      let normalizedPath = op.path;
      const providerPrefix = "/v1/creators/{creatorId}/integrations/providers/";
      if (normalizedPath.startsWith(providerPrefix)) {
        const slug = normalizedPath.slice(providerPrefix.length);
        assert.ok(slugSet.has(slug), `Unknown provider slug "${slug}" in ${op.operation_id}`);
        normalizedPath = `${providerPrefix}{provider}`;
      } else if (normalizedPath.startsWith("/webhooks/")) {
        const slug = normalizedPath.slice("/webhooks/".length);
        assert.ok(slugSet.has(slug), `Unknown webhook provider slug "${slug}" in ${op.operation_id}`);
        normalizedPath = "/webhooks/{provider}";
      }
      const methodKey = op.http_method.toLowerCase();
      assert.ok(
        spec.paths[normalizedPath]?.[methodKey],
        `operation-expansion-144 route ${op.http_method} ${op.path} (normalized: ${normalizedPath}) missing from OpenAPI spec`
      );
      if (
        (op.lifecycle_stage === "execute_operation" || op.lifecycle_stage === "import_items") &&
        op.operation_name !== "source_audio_download" &&
        op.operation_name !== "managed_app_connect"
      ) {
        assert.ok(
          Object.hasOwn(mapping, op.operation_name),
          `TaggedOperationRequest missing operation "${op.operation_name}" from ${op.operation_id}`
        );
      }
    }
  }

  // 8. Baseline diff/contract comparison
  const baselineText = readFileSync(resolve(repoRoot, baselineRelPath), "utf8");
  checkSafetyText(baselineText, baselineRelPath);
  const baseline = JSON.parse(baselineText);
  const current = extractContractSnapshot(spec);

  assert.equal(current.openapiVersion, baseline.openapiVersion, "Baseline drift: openapiVersion changed");
  assert.deepEqual(current.targetProviderSlugs, baseline.targetProviderSlugs, "Baseline drift: targetProviderSlugs changed");
  assert.deepEqual(current.jobStates, baseline.jobStates, "Baseline drift: jobStates changed");
  assert.deepEqual(current.remoteStates, baseline.remoteStates, "Baseline drift: remoteStates changed");
  assert.deepEqual(current.stepOutcomes, baseline.stepOutcomes, "Baseline drift: stepOutcomes changed");
  assert.deepEqual(current.errorEnvelopeRequiredFields, baseline.errorEnvelopeRequiredFields, "Baseline drift: errorEnvelopeRequiredFields changed");

  for (const [opName, expectedMeta] of Object.entries(baseline.taggedOperations ?? {})) {
    assert.ok(Object.hasOwn(current.taggedOperations, opName), `Baseline drift: removed tagged operation "${opName}"`);
    assert.deepEqual(
      current.taggedOperations[opName].required,
      expectedMeta.required,
      `Baseline drift: required fields changed on tagged operation "${opName}"`
    );
  }

  for (const [endpointKey, expectedEndpoint] of Object.entries(baseline.endpoints ?? {})) {
    const actualEndpoint = current.endpoints[endpointKey];
    assert.ok(actualEndpoint, `Baseline drift: endpoint removed "${endpointKey}"`);
    assert.equal(actualEndpoint.operationId, expectedEndpoint.operationId, `Baseline drift: operationId changed for ${endpointKey}`);
    assert.equal(actualEndpoint.securityScope, expectedEndpoint.securityScope, `Baseline drift: securityScope changed for ${endpointKey}`);
    for (const hdr of expectedEndpoint.requiredHeaders) {
      assert.ok(actualEndpoint.requiredHeaders.includes(hdr), `Baseline drift: required header "${hdr}" removed from ${endpointKey}`);
    }
    for (const status of expectedEndpoint.statusCodes) {
      assert.ok(actualEndpoint.statusCodes.includes(status), `Baseline drift: status ${status} removed from ${endpointKey}`);
    }
    for (const [status, expectedHeaders] of Object.entries(expectedEndpoint.responseHeaders ?? {})) {
      const actualHeaders = actualEndpoint.responseHeaders?.[status] ?? [];
      for (const hdr of expectedHeaders) {
        assert.ok(
          actualHeaders.includes(hdr),
          `Baseline drift: response header "${hdr}" removed from ${status} on ${endpointKey}`
        );
      }
    }
  }

  return {
    openapi: spec.openapi,
    pathsCount: Object.keys(spec.paths).length,
    operationsCount: seenOperationIds.size,
    providersCount: schemas.TargetProviderSlug.enum.length,
    taggedOperationsCount: Object.keys(mapping).length,
    baselineEndpointsCount: Object.keys(baseline.endpoints ?? {}).length
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const report = verifyOpenApiIntegrations();
  console.log(JSON.stringify({ ok: true, ...report }, null, 2));
}
