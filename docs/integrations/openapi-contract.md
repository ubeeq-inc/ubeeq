# Brand-Neutral Integrations OpenAPI 3.1 Contract & Codegen Guide

Status: M1c Baseline (`openapi: "3.1.0"`)
Canonical Source: `openapi/integrations.openapi.yaml`
Synced JSON Companion: `openapi/integrations.openapi.json`
Baseline Snapshot: `migration/fixtures/integrations/openapi-contract-baseline.json`

---

## 1. Overview & Endpoints

The canonical OpenAPI 3.1 specification defines two strictly separated HTTP surfaces:

1. **Creator-Scoped API (`/v1/creators/{creatorId}/integrations/...`)** — authenticated via `bearerAuth` and trusted host context (never client-supplied tenant or billing flags):
   - Capabilities: `GET /providers`, `GET /providers/{provider}`
   - Applications: `GET/POST /applications`, `GET/PATCH/DELETE /applications/{id}`, `POST /applications/{id}/rotate`
   - Connections: `GET/POST /connections`, `GET/PATCH/DELETE /connections/{id}`, `POST /connections/{id}/reauthorize`, `GET /connections/{id}/destinations`, `GET /connections/{id}/activity`
   - Inventories & Imports: `GET/POST /connections/{id}/inventories`, `GET /inventories/{id}/items`, `POST /imports`
   - Previews & Approvals: `POST /previews`, `GET/PATCH /previews/{id}`, `POST /previews/{id}/approvals`
   - Operations & Durable Jobs: `GET/POST /operations`, `GET /jobs`, `GET /jobs/{id}`, `POST /jobs/{id}/cancel`, `POST /jobs/{id}/reconcile`, `POST /jobs/{id}/retry`
   - Receipts: `GET /receipts/{id}`

2. **Public Ingress (`security: []`)** — separate unauthenticated ingress routes:
   - `GET/POST /oauth/integrations/{provider}/callback` (single-use state, server-side code exchange, local-path redirect with `Cache-Control: no-store`)
   - `GET /webhooks/{provider}` (challenge verification returning `200 text/plain`)
   - `POST /webhooks/{provider}` (raw-byte `application/octet-stream`, `application/json`, `application/x-www-form-urlencoded` preserving wire bytes for HMAC verification)

---

## 2. Protocol & Safety Invariants

- **Error Envelope (`IntegrationError`):** `{ code, message, retryable, requestId, nextAction }` across `400`, `401`, `403`, `404`, `409`, `422`, `429` (`Retry-After` required), and `503`.
- **Idempotency (`Idempotency-Key`):** Required on every mutating creator-scoped endpoint (`POST`, `PATCH`, `DELETE`). Reusing a key with a mismatched canonical request digest returns `409 Conflict`.
- **Optimistic Revision Preconditions (`If-Match`):** Required on all mutable state changes (`PATCH`, `DELETE`, `rotate`, `reauthorize`, `approvals`, `cancel`, `reconcile`, `retry`).
- **Response Headers:** `Location` on all `201`, `202` (creator-scoped), `302`, `303` responses; `Cache-Control: no-store` on all credential/authorization endpoints; `ETag` on stateful resource reads/writes.
- **Explicit Tagged Operation Schemas (`TaggedOperationRequest`):** `oneOf` discriminated on `operation` with `schemaVersion: "1"` and `additionalProperties: false`. Publication/draft/schedule/handoff requests require explicit `visibility`, `notify`, and `subscriberEmail` (never inferred from omitted fields). Mutations of existing remote output (`update`, `remote_update`, `withdraw`, `delete`, `remote_delete`) require `remoteReceiptId` and `expectedRemoteVersion`.
- **Durable State Enums:** `JobState` (14 states), `RemoteState` (6 states), and `StepOutcomeKind` (7 outcomes).
- **R5 Guardrail:** `TargetProviderSlug` covers strictly the 36 target providers (`INT-01`–`INT-36`). Ranks 37–65 remain in the roadmap and are rejected if promoted into `TargetProviderSlug`.

---

## 3. Unified `/providers` Projection (M1b Caveat #1)

On-disk capability manifests differ across host compositions:
- `UB` (`manifests/ub-*.capability-manifest.json`): uses `policy_gates`
- `Commercial` (`CommercialCapabilityManifest`): uses `product_policy`, `availability`, `ownerModel`, `policy.retainedHostCompatibility`
- `ES`, `NF`, `BP` (`migration/capability-manifest.json`): use `product_features` and `policy_module`

The OpenAPI `/providers` and `/providers/{provider}` responses unify these into `ProviderCapabilitySummary` (`productCode` in `UB | ES | NF | BP | COMMERCIAL`, `registrationModes`, `planEligibility`, `featureGates`, `limits`, `acceptedMedia`, `audiences`, `readiness`, `reasonCodes`, `operations`, and nullable `operatorDiagnostics` populated only for authorized operators).

---

## 4. Tooling, Diff Checking & Codegen Workflow

Zero-dependency Node `>=22.5.0` scripts maintain and verify the contract offline:

- `npm run codegen:openapi` — parses `openapi/integrations.openapi.yaml` via `scripts/lib/openapi-yaml.mjs`, writes synced `openapi/integrations.openapi.json`, and emits pure browser-safe TypeScript contracts into both:
  - `packages/integrations/src/generated/` (`@ubeeq/integrations/contracts`)
  - `packages/studio-ui/src/generated/` (`@ubeeq/studio-ui/contracts`)
- `npm run verify:openapi` — validates OpenAPI 3.1 structure, `$ref` resolution, §3/§5 invariants, `operation-expansion-144.json` alignment, `openapi-contract-baseline.json` diff invariants, R5 ranks 37–65 exclusion, brand neutrality, and secret hygiene.
- `npm run check:openapi-codegen` — fails non-zero if JSON companion or generated TypeScript contracts drift from `openapi/integrations.openapi.yaml`.
- `npm run test:openapi` — runs positive and negative unit tests (`scripts/test/openapi-integrations.test.mjs`).
