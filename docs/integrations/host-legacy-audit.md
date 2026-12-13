# Multi-Product Host & Legacy Integrations Audit (M1a / R0)

**Scope:** Independent verification of existing HTTP routes, legacy schemas, credential custody, worker lanes, and provider capabilities across all five repositories (`UB`, `Commercial`, `ES`, `NF`, `BP`) ahead of `M1b` (144-row operation expansion & capability manifests) and `M1c` (OpenAPI 3.1 contract scaffold).

> **Public Boundary Note:** This shared document lives in `ubeeq` and uses product codes (`UB`, `Commercial`, `ES`, `NF`, `BP`) rather than proprietary hosted product brand names. Full host-specific line-by-line cross-references live in each host repository's own audit file (`Commercial`: `docs/host-legacy-audit.md`; `ES`, `NF`, `BP`: `migration/host-legacy-audit.md`).

---

## 1. Sibling Worktrees & Verified Baseline States

All M1a work runs in isolated sibling git worktrees on branch `feat/rust-integrations`; the five default local checkouts remain untouched.

| Product Code | Sibling Worktree | Base Branch / Ref | Base Commit SHA |
|---|---|---|---|
| `UB` | `../ubeeq-rust-integrations` | `origin/main` | `ad6b69e844833c08a4afebc246a92c4dda3ce1f3` |
| `Commercial` | `../ubeeq-commercial-rust-integrations` | `origin/main` | `1d9d72c6e4316ff79e27f548314ee38a6902051d` |
| `ES` | `../<product-es>-rust-integrations` | `feat/<es>-rust-lambda-dev-qualification` | `5a135f9380f6e0f5dadebe4de8b5228803c8ab38` |
| `NF` | `../<product-nf>-rust-integrations` | `feat/<nf>-rust-lambda-dev-qualification` | `add70eed28c620e9e04d8fa4d0e250848ba2cc74` |
| `BP` | `../<product-bp>-rust-integrations` | `feat/<bp>-rust-lambda-dev` | `c2033e5fc550b7b08fcc76759a1f2e65ec582cb3` |

---

## 2. Existing HTTP Routes & Surface Inventory

### 2.1 `UB` (`ad6b69e`)
`UB` exposes **zero** `/studio/integrations/*` or `/api/integrations/*` connector routes. Existing integration-adjacent HTTP endpoints:
- **Node Reference Runtime (`packages/runtime/src/server.ts`, re-exported by `apps/reference-api/src/server.ts`):**
  - Health & discovery: `GET /health` (`883`), `GET /.well-known/ubeeq` (`884`), `GET /ready`, `GET /diagnostics` (`885-889`). Routing guard (`908`) rejects anything outside `/v1/` and `/studio/` with `404`.
  - Website hosting connections: `/v1/websites/hosting-connections*` (`916-920`, `apps/reference-api/src/website-hosting-connections.ts`), `GET /v1/websites/catalogue` (`921-932`), `/v1/websites/*/hosting*` (`933-937`).
  - Works & publications: `POST /v1/works/:workId/publications` (`1282-1295`), `PUT /v1/works/:workId/publications/:dest` & `PUT /studio/works/:workId/publications/:dest` (`1296-1339`, supports `published: false` withdrawal).
  - Operations: `POST /v1/operations/jobs/run-next` (`1254`), `GET /v1/operations/jobs` (`1255`), `POST /v1/operations/jobs/:id/recover` (`1256-1267`), `POST /v1/operations/jobs/:id/cancel` (`1268-1269`), `/v1/operations/holds*` (`1270-1273`), `/v1/operations/review-cases*` (`1274-1277`).
  - Portability: `GET /v1/exports/me` (`1375-1384`), `POST /v1/imports/validate` (`1385`), `POST /v1/imports` (`1386-1439`).
- **Commerce (`packages/commerce-runtime/src/runtime.ts:214,335-336`):**
  - `POST /api/webhooks/paypal/:connectionId` (1 MiB raw body cap; tested in `apps/reference-api/test/commerce.test.mjs`).
- **Rust (`deployments/aws-serverless/migration-control-rust/src/reference_api.rs`):**
  - Parity handler for `/v1/*` and `/studio/works/:workId/publications/:dest` (`4967-6620`, `7073-7081`). Zero `/studio/integrations/*` or `/api/integrations/*` routes in Rust.

### 2.2 `Commercial` (`1d9d72c`)
- **Rust (`packages/api-runtime/rust/src/http.rs`):**
  - Handles `/commercial/*` (including `GET /commercial/creators/:creatorId/connections` at `109, 745-749` and `GET /commercial/creators/:creatorId/connections/:id` at `116, 763-773, 2247-2269`), `/brand/info`, and `/studio/works/*/discovery` guards (`2389-3260`). Zero `/studio/integrations/*`, `/api/integrations/*`, OAuth callback, or webhook routes in Rust.
- **TypeScript Express (`packages/api-runtime/src/retained-host/hostConnectorHttp.ts` + `retained-social/verifiedSocialRouter.ts`):**
  - **Path-mirroring (`verifiedSocialRouter.ts:98-103`):** `createVerifiedSocialRouter({ mirrorNativePaths: true })` automatically mounts `/api` <-> non-`/api` aliases (`/api/*` -> `/*`, and `/studio/*` or `/integrations/*` -> `/api/...`) for all registered connector routes, and `hostConnectorHttp.ts:43,46,67-70` + `patreonRuntime.ts:44` mount both `/api` and root prefixes.
  - **Raw-body webhooks (`express.raw`, `hostConnectorHttp.ts:42-46`, `instagram/http.ts:34-35`):**
    - `POST (/api)?/webhooks/vimeo`, `POST (/api)?/webhooks/fanvue` (`express.raw` 256 KiB, `vimeoFanvueWebhooks.ts`)
    - `POST (/api)?/webhooks/patreon` (`express.raw` 1 MiB, `patreonRuntime.ts:45`)
    - `GET/POST /webhooks/instagram` (`express.raw` 10 MiB, `x-hub-signature-256`, `instagram/http.ts:34-35`)
  - **JSON-body webhooks (`express.json`, `createGhostWordPressRuntime.ts:28,121-126`, `ghostWordPressCommands.ts:48-49`):**
    - `POST (/api)?/webhooks/ghost/:connectionId` (`x-ghost-webhook-secret`, `x-ghost-event-id`)
    - `POST (/api)?/webhooks/wordpress/:connectionId` (`x-wordpress-signature`, `x-wordpress-event-id`, `x-wordpress-timestamp`)
  - **Public OAuth callbacks & signed media delivery (signed single-use nonce / allowlisted):**
    - `GET (/api)?/integrations/instagram/oauth/callback` (`instagram/http.ts:37`) + signed media `GET (/api)?/integrations/instagram/delivery/:publicationId/:slot/:capability` (`38`)
    - `GET (/api)?/public/work-announcements/:eventId/media/:workId/:componentId` (`legacyWorkMediaHttp.ts:57`) + `GET (/api)?/studio/announcements/media/:creatorId/:filename` (`legacyWorkMediaHttp.ts:71`)
    - `GET (/api)?/support/identity` (`retained-support/supportHttp.ts:24`, mounted at `hostConnectorHttp.ts:50`)
    - `GET (/api)?/integrations/{deviantart,tumblr,youtube,soundcloud}/callback`, `GET (/api)?/integrations/{vimeo,fanvue,flickr,smugmug,patreon}/oauth/callback`, `GET (/api)?/me/patreon-link/callback`, `GET (/api)?/integrations/reddit/callback`
  - **Authenticated `/studio/*`, `/api/*`, `/integrations/*`, `/works/*`, `/me/patreon-link*`, `/access/patreon/*`, `/support/*`:**
    - Discovery & readiness (`hostWorkspaceReads.ts:78-174`): `GET (/api)?/studio/collections`, `GET (/api)?/studio/work-publishing-destinations`, `GET (/api)?/studio/integrations/capabilities`, `GET (/api)?/v1/integrations*`, `GET (/api)?/studio/integrations/:platform/announcement-import-readiness`.
    - Announcement private media & legacy integration collections: `GET (/api)?/studio/announcements/media/private/:creatorId/:filename` (`legacyWorkMediaHttp.ts:72`), `POST/PATCH/PUT (/api)?/studio/integrations/collections{,/:ubeeqCollectionId,/:ubeeqCollectionId/assets}` (`nativeLegacyCollectionHttp.ts:6-9` via `deviantArtManagementRoutes.ts:12`).
    - Collection HTTP (`hostConnectorHttp.ts:48` -> `retained-preparation/collection-http/`): `collectionCoreRoutes.ts` (`(/api)?/studio/collections{,/:collectionId,/:collectionId/works}`), `collectionRouteManifest.ts` & `collectionImageRoutes.ts` (`(/api)?/studio/creators/:creatorId/collection-organization{,/*}` 37 organization + 3 cover-rendition/source routes, plus `(/api)?/studio/creators/:creatorId/collections/:collectionId/metadata{,/*}` and `(/api)?/studio/creators/:creatorId/collection-metadata/{import-preview,import}`), and `collectionAnnouncementRoutes.ts` (`(/api)?/studio/creators/:creatorId/announcement-{preferences,link-sources}`, `(/api)?/studio/collections/:collectionId/{announcement-*,releases*}`, `(/api)?/studio/announcement-plans*`, `(/api)?/studio/announcements/:announcementId/{record,duplicate,follow-up,reschedule,retry}`, `(/api)?/studio/announcement-rows/:logicalRowId`).
    - Full routers across DeviantArt (including `POST (/api)?/studio/works/:workId/deviantart-gallery-order`), Tumblr (`GET/POST (/api)?/studio/integrations/tumblr`, `/studio/works/:workId/{preview,publish,publications*}/tumblr*`), YouTube (`/api/works/:workId/youtube/publications*` & `/api/youtube/publications/:publicationId/{publish,review,recover}`), SoundCloud, Discord (`/studio/integrations/discord/{configuration,destinations}` & `/api/studio/discord-*`), Vimeo (`/(api/)?vimeo/publications*`), Fanvue (`/(api/)?fanvue/publications*`), WordPress (`/(api/)?wordpress/publications*`), Ghost (`/(api/)?ghost/publications*`), Flickr, SmugMug, Patreon (`/me/patreon-link*`, `/access/patreon/*`, `/works/:workId/patreon/*`, `/integrations/patreon/*`), Instagram, Professional (Facebook Pages & LinkedIn), Reddit, Bunny, shared connections (`sharedIntegrationRoutes.ts`), support (`(/api)?/support/*`), activity (`GET (/api)?/studio/integrations/activity` + `/activity/*`) / announcement imports, and `website-hosting` (`defaultHostAssembly.ts:135` -> `retained-websites/websiteSourceHttp.ts:17,45`, `(/api)?/studio/creators/:creatorId/websites{,/*}` with `express.json`/`express.raw` 10 MiB parsers, `websiteHostingConnectionRoutes.ts`, `websiteHostingRoutes.ts`).
    - **Route Matching Precedence (`routes-and-mirroring.json` `routeMatchingPrecedence`):** Evaluates `rawBodyWebhooks` -> `jsonBodyWebhooks` -> `publicOAuthCallbacks` -> `publicSignedMediaDelivery` -> `publicSupportIdentity` -> `authenticatedExactRoutes` -> `authenticatedRoutePrefixes` so the 20 public routes shadowed by `authenticatedRoutePrefixes` wildcards always resolve as public first.
  - **Bluesky (`INT-10`):** No local `/oauth/bluesky/*` HTTP endpoint in `Commercial`. `blueskyAnnouncement.ts` & `announcementProviderDriver.ts` call an external isolated Bluesky OAuth broker (`BLUESKY_OAUTH_SERVICE_URL` + HMAC `BLUESKY_OAUTH_INTERNAL_SECRET`) and verify readback via `public.api.bsky.app`.

### 2.3 `ES` (`5a135f93`)
- **Rust (`deploy/regional-canaries/rust/src/bin/reference-api.rs:708-765, 1255-1314` + `identity.rs`):**
  - Public endpoints: `GET/HEAD /health`, `GET/HEAD /application-features`, `GET/HEAD /oauth/bluesky/client-metadata.json`, `GET/HEAD /oauth/bluesky/jwks.json` (EC P-256, rejects `"d"`).
  - Public webhooks: `GET/HEAD/POST /webhooks/instagram`, `POST /webhooks/vimeo`, `POST /webhooks/fanvue`, `POST /webhooks/patreon`.
  - Authenticated reads & DA presets: `/studio/integrations/bluesky/{accounts,configuration}`, `/api/integrations/instagram/configuration`, `/studio/integrations/{youtube,soundcloud}/{accounts,configuration}`, `/studio/integrations/deviantart/{accounts,configuration,accounts/:id/profile,accounts/:id/jobs,accounts/:id/galleries,accounts/:id/default-tags*,accounts/:id/default-labels*,accounts/:id/tag-policy/preview}`, `/studio/works/:id/destinations/deviantart/poll`, `/studio/integration-operations*`.
- **TypeScript (`apps/api/src/app.ts` + `hostedApplication.ts`):**
  - Discovery & catalog: `GET /studio/integrations/capabilities` (`7044`), `GET /api/v1/integrations` (`7057`, `version: 'v1'`, `scope: 'discovery_and_external_account_read'`), `GET /api/v1/integrations/:platform` (`7114`), `GET /api/v1/integrations/:platform/connections` (`7134`), `GET .../operations` (`7152`), `GET .../publications` (`7159`), `POST /studio/integrations/preflight` (`7166`), `GET /studio/integrations/:platform/announcement-import-readiness` (`7092`).
  - Full OAuth, management, publishing, and sync routes across all 15 catalog + 4 extra providers. Note: `hostedApplication.ts:16-17,45` accepts `announcementImportService` and `directMessaging*` via `PersistentRuntimeOptions` (wired in `persistentServer.ts:48-49` and `dev.ts`), while `redditService` and `professionalService` (Facebook/LinkedIn) remain `dev.ts`-only.

### 2.4 `NF` (`add70ee`)
- **Rust (`apps/api/rust/src/{main,eligibility}.rs`):**
  - Standalone: `GET /health` (`200`, `policy: "<nf>.eligibility"`), `POST /admission` (`409 eligibility_not_configured` when `subjectId` present; `400 invalid_admission_request` otherwise).
  - Managed (`ApiHost` -> `ubeeq-commercial-managed-runtime`): `/brand/info`, `/commercial/*` (including `/commercial/creators/:id/connections*`), `/discovery*` & `/public/discovery*` blocked with `404 {"code":"FEATURE_DISABLED"}`. Feature flags: `discovery: false`, `challenges: false`, `organizations: false`, `linkedinOrganizationPublishing: false`, `registrationMode: "invite_only"`.
  - `eligibility.rs` (`publication_decision`): 5-stage fail-closed gate (1. violence/exploitation -> `rejected`, 2. `nuditySignal == "explicit_sexual"` -> `rejected` while `artistic_nudity` allowed, 3. `adultSubjectAssuranceConfirmed != true` -> `pending_review`, 4. `detectedMinAgeEstimate < 18.0` -> `pending_review`, 5. `ageDetectionConfidence < 0.90` -> `pending_review`).
- **Node/TS (`apps/api/src/`):**
  - Hosted Lambda (`lambda.mjs`) delegates `/health` & `/admission` to `legacy-lambda.mjs` and all other routes + `workerHandler` to `commercial-lambda.mjs` (inheriting `Commercial`'s `RetainedHostConnectorHttp`).
  - Local standalone SQLite server (`server.mjs` + `local-runtime.mjs`) mounts **only**:
    - `local-flickr.mjs`: `/studio/integrations/flickr/{callback,connections,migrations/:id/*,connections/:id/*}` (`import-references`, `confirm-sources`, `resume-sources`, `album-inventory`).
    - `local-smugmug.mjs`: `/studio/integrations/smugmug/{callback,connections*,migrations/:id/*,inventory-jobs*}` (`import-references`, `import-originals`, `import-selected`).
    - `directMessaging.mjs`: `GET/POST /webhooks/whatsapp`, `GET /v1/integrations/whatsapp/links`, `POST /v1/integrations/whatsapp/link-challenges{,/revoke,/consume}` (`/consume` returns `410`).
  - Legacy vanilla-JS Studio UI (`apps/web/src/{flickr-*,smugmug-*,whatsapp-*}.js`) coexists alongside `apps/product-web/` (`@ubeeq-commercial/product-web` wrapper with `discovery: false`).

### 2.5 `BP` (`c2033e5`)
- **Rust (`apps/api/rust/src/{main,policy}.rs`):**
  - Standalone: `GET /health` (`200`, `appCode: "BP"`, `policy: "<bp>.brand-safety"`).
  - Managed (`ApiHost`): `organization_billing_manager_enabled() -> true`, `registrationMode: "organization_first"`, `organizations: true`, `organizationApprovalGateDefault: true`, `linkedinOrganizationPublishing: true`, `discovery: false`, `challenges: false`. Both `/discovery*` and `/challenges*` (and `/public/*` variants) return `404 {"code":"FEATURE_DISABLED"}`.
  - `policy.rs` (`evaluate_bp_signals` / `BP` brand-safety evaluator): 5-stage fail-closed gate (1. safety violations -> `Rejected`, 2. trademark/deceptive signal -> `Restricted`, 3. deceptive/spam text flags -> `Restricted`, 4. `approval_blocked`: fails closed with `PendingReview` / `ORGANIZATION_APPROVAL_CONTEXT_UNAVAILABLE` if any of `is_organization_publication`, `organization_approval_required`, `publication_approved_by_admin` is missing, and `ORGANIZATION_APPROVAL_REQUIRED` if required and not approved by admin, 5. `Eligible`).
- **Node/TS (`apps/api/src/`):**
  - Zero local Node provider files (`apps/web/` absent). 100% of connector routes and Studio UI delegate to `Commercial` (`createConfiguredCommercialRuntime` / `createProductLambdaHandlers` / `@ubeeq-commercial/product-web`) with `BP` product pack & organization approval rules (`apps/api/test/api.test.mjs:55-100`).

---

## 3. Legacy Schemas & Persistence

| Host | Primary Store(s) | Legacy Account / Job / Hold / Provider Schemas |
|---|---|---|
| `UB` | In-memory / SQLite (`@ubeeq/adapter-local`) / DynamoDB (`adapters/aws/src/index.ts`, `pk = "${repository}#${id}"`, `sk = "record"`, GSI `repository-id-index`) | `packages/persistence/src/index.ts:198-213`: `IntegrationAccountRecord` (`instanceId`, `homeCellId`, `dataHomeRegion`, `routingRevision`, `creatorId`, `connectorId`, `credentialReference?`, `health`), `SyncCursorRecord`, `IntegrationJobRecord` (`queued\|running\|completed\|failed\|cancelled`), `HostRecord`. `local-connector-tables.ts` defines SQLite table names (`ubeeq_reddit_records`, `ubeeq_tumblr_records`, `ubeeq_tumblr_quota`, `ubeeq_vimeo`, `ubeeq_smugmug_state`, `ubeeq_patreon_state`). `rust/packages/durable-jobs/src/lib.rs` defines `Store`, `Notifications`, `ObservedLease`, `Queue`. |
| `Commercial` | `CommercialStore` (`hostRecords`) + `NativeSocialStore` + DynamoDB `SnapshotTable` | `snapshot.rs:3402-3416` reads `integrationAccounts` (by `creatorId`) and `integrationJobs` (by `integrationAccountId`). `job_leases.rs` fences jobs via `state = "leased"`, `leaseExpiresAt > now`, `correlationId` suffix. `connectorRealm.ts:8` stores 10 families (`bunny`, `wordpress`, `fanvue`, `vimeo`, `ghost`, `reddit`, `flickr`, `patreon`, `smugmug`, `professional`) under `namespace = 'retained-configured-connector-records'`, `scope = [instanceId, tenantId, family]`, `key = [kind, id]`, with `connectorHeaders` epoch & chunked `RetainedConnectorJsonPackets`. |
| `ES` | DynamoDB `CONTENT_CORE_TABLE` + `PATREON_INTEGRATION_TABLE` + local SQLite (no Postgres) | `integrationAccounts` -> `EXTERNAL_ACCOUNT` (`PK = EXTERNAL_ACCOUNT#<id>`, `SK = PROFILE`, `GSI1PK = CREATOR_EXTERNAL_ACCOUNT#<creatorId>`, `GSI2PK = USER_EXTERNAL_ACCOUNT#<userId>`), `TOKEN_REFRESH_LEASE`, `CREATOR_ASSIGNMENT#<creatorId>`. `integrationJobs` -> `SYNC_JOB#<jobId>` + `SYNC_LOG#<createdAt>#<logId>` + `SYNC_CHECKPOINT#<type>#<id>`. `integration_holds` -> `INTEGRATION_REVIEW_HOLD_TARGET#<type>#<id>`. `COLLECTION_ORGANIZATION` (`PK = TENANT#<t>#CREATOR#<c>`). Per-provider entities: `TUMBLR_*`, `VIMEO_*`, `FANVUE_*`, `DISCORD_BOT#`/`COMMUNITY_*`, `FLICKR_*`, `SMUGMUG_CREDENTIAL#`, `TENANT#<t>#WORDPRESS`, Ghost `MANIFEST`/`CHUNK`, `BUNNY_*`, and `PATREON_INTEGRATION_TABLE` (`PK = integrationId = "patreon#<tenantId>"`, `SK = recordId = "<category>#<mapKey> | #revision"`). |
| `NF` | Local SQLite (`adapters/local`) + inherited `Commercial` store in hosted mode | Local tables: `<nf>_flickr_albums`, `<nf>_smugmug_state`, `<nf>_smugmug_inventory_runs`, `<nf>_smugmug_sources`, `direct_messaging_inbox`, `direct_messaging_outbox`. Hosted mode uses `Commercial` store + `<nf>.eligibility`. |
| `BP` | Inherited `Commercial` store | Uses `Commercial` `organization-publication` namespace (`requestId`, `workRevision`, `assetVersions`, `reviewedByUserId`, `status`), `integrationAccounts`/`integrationJobs` snapshots, and `retained-configured-connector-records`. |

---

## 4. Credentials-by-Reference, Secret Storage & Redaction

1. **Envelope format (`UB` `packages/integrations/src/credential-envelope.ts:13-40` & `ES` `externalCredentials.ts` / `vimeo_reconciliation.rs:122-159`):**
   - AES-256-GCM string: `"v1.<iv_12B_b64url_nopad>.<tag_16B_b64url_nopad>.<ciphertext_b64url_nopad>"` with 32-byte key (`SHA-256(EXTERNAL_TOKEN_ENCRYPTION_KEY)` in `Commercial`/`ES`).
2. **Custody & Port Contracts:**
   - `UB` `@ubeeq/extension-sdk` (`index.ts:289-302`) defines `ConnectorAppCredentialsPort` (`mode: "byo_credentials" | "platform_managed"`) enforced for `owner | admin` roles (`runtime/src/server.ts:1474-1478`), plus `CredentialVault` port (`integrations/src/index.ts:78-96`) requiring cell-namespaced opaque references (`verifyCredentialVaultContract`).
   - `Commercial` uses `PlatformManagedAppCredentialsAdapter` (`oauth/platformManagedOAuth.ts`), `ConfiguredConnectorConfiguration` (`connectorConfiguration.ts` — populated from Secrets Manager `connectorSecretArns` in `managedDeployment.ts`), and per-connection encrypted vaults such as `RetainedSmugMugCredentialVault` (`smugMugCredentialVault.ts`, binding reads to `(actorId, creatorId, connectionId, reference)`).
   - `ES` stores `v1.` encrypted fields on `ExternalAccount`, `ExternalPlatformCredential`, `DiscordBotConnection`, `CommunityDestination`, `VimeoConnection.credentialRef`, `VimeoPublication.uploadAuthorization`, `YouTubeUploadState.sessionEncrypted`, `FanvueConnection`, and `SMUGMUG_CREDENTIAL#<ref>`. Bluesky stores a sentinel (`managed-by-bluesky-oauth-service`) while actual tokens/DPoP keys stay in the isolated broker.
   - `NF` local routes store opaque refs (`adapters.credentials.write`) requiring 32+ char `CREDENTIAL_ENCRYPTION_KEY` and `DELIVERY_SIGNING_KEY` in persistent mode.
3. **Refresh Lease & Redaction:**
   - `ES` serializes token refresh via conditional DynamoDB `SK = TOKEN_REFRESH_LEASE` (60s TTL) and re-reads current account/creator authority before persisting (`externalAccountSession.ts`, `community_deviantart_session.rs`).
   - Redaction: `UB` `GET /v1/exports/me` strips `credentialReference` (`credentialExcluded: true`) and `POST /v1/imports` forces `health: "blocked"`, `credentialReference: undefined`; `Commercial` Rust `connection_summary` (`http.rs:2831-2833`) returns only `{id, connectorId, health}`; `ES` Rust `external_accounts.rs` strips tokens, `rawPayload`, `profileFingerprint`, and `payload`, and masks `Bearer ...` and `access_token|refresh_token|client_secret` in `/studio/integration-operations/:id/logs`.

---

## 5. Operation Owners & Active Worker Lanes

- **`UB`:** `packages/integrations/src/externalSyncEngine.ts` (priority & retry classifier), `persistentMessagingWorker.ts` (SQLite inbox/outbox), `rust/integrations/vimeo` (`ubeeq-vimeo`: `upload.rs` TUS `*.vimeo.com` URL validation & `upload-offset` checks, `video.rs` `api.vimeo.com/videos/{id}` status mapping — not yet wired into Lambdas).
- **`Commercial`:** `managedWorker.ts` (`runNextJob`), `RetainedHostWorker` (`retained-host/hostWorker.ts:34-62`) cycling **25 round-robin non-Core lanes** (`announcement-imports`, `native-social`, `native-sync`, `native-sync-reservations`, `youtube`, `youtube-reservations`, `instagram-reservations`, `collections`, `metadata-outbox`, `feedback-schedules`, `reddit`, `professional-reddit-reservations`, `cms-reservations`, `smugmug-original-outcomes`, `vimeo-fanvue-reservations`, `vimeo-upload`, `vimeo-readback`, `measured-media-recovery`, `source-repair`, `source-cleanup`, `image-outbox`, `content-workflows`, `content-releases`, `saved-announcements`, `discovery`). Rust binaries `commercial-image-worker.rs` and `commercial-provisioning.rs` do not handle integrations yet.
- **`ES`:** **7 Rust integration/API Lambdas** in `deploy/regional-canaries/rust/src/bin/` (`reference-api`, `external-sync` [DeviantArt + SoundCloud + `DisplayImage`], `tumblr-publish` [creator-owned only + hourly/daily quota], `vimeo-upload` [TUS], `vimeo-reconciliation`, `publication-reconciliation`, `community-delivery` [Discord/Bluesky/DeviantArt/Tumblr]) alongside TS Lambda handlers (`hostedApplication.ts`, `externalSyncHandler.ts`, `externalSyncScheduler.ts`, `vimeoUploadHandler.ts`, `vimeoReconciliationHandler.ts`, `tumblrPublishHandler.ts`, `communityDeliveryHandler.ts`, `publicationReconciliationHandler.ts`) and local `dev.ts`/`persistentServer.ts`.
- **`NF`:** Rust workers `<nf>-image-worker` and `<nf>-provisioning` enforce `provider_settlement = false, manual_settlement = true` (manual settlement only); hosted connector execution delegates to `Commercial`.
- **`BP`:** Rust workers `<bp>-image-worker` and `<bp>-provisioning` enforce `provider_settlement = true, manual_settlement = false` (provider settlement only); hosted connector execution delegates to `Commercial`.

---

## 6. Provider Resolution: 15 Catalog + 7 Extra Retained + 21 New Target Providers

Ranks 37–65 (`Potential` providers in `integration-research/roadmap.csv`) remain in the roadmap and are explicitly out of scope.

### 6.1 15 Catalog Providers (`INT-01`–`INT-10`, `INT-18`, `INT-25`, `INT-27`, `INT-28`, `INT-30`)

| ID | Provider | `UB` (`ad6b69e`) | `Commercial` (`1d9d72c`) | `ES` (`5a135f93`) | `NF` (`add70ee`) / `BP` (`c2033e5`) | Verified Discrepancies vs `rust-acceptance.csv` & Manifests |
|---|---|---|---|---|---|---|
| `INT-01` | Vimeo | TS clients + Rust `ubeeq-vimeo` (`upload.rs`, `video.rs`) | Full TS HTTP, OAuth, queue, lease, webhooks (`vimeoFanvue*`), `surface: studio`, `configuration_required` | TS HTTP + Rust `vimeo-upload`, `vimeo-reconciliation`, `vimeo_webhook` | Both inherit `Commercial` | `ES` `integration-registry.json` says `api_only`, `integrationStandard.ts` says `studio`; Rust crate lacks OAuth/ticket/webhook/disconnect. |
| `INT-02` | WordPress | TS `wordpress-{client,contracts,renderer}.ts` | Full TS HTTP + webhooks (`surface: api_only`, `configuration_required`) | Full TS HTTP + `DynamoWordPressSnapshotRepository` (`api_only`) | Both inherit `Commercial` | CSV notes "ES API only"; both `Commercial` and `ES` expose `surface: api_only`; Studio UI selector & conflict UI required in R1+. |
| `INT-03` | Tumblr | TS `tumblr.ts` | Full TS HTTP, OAuth, shared grants, NPF, gallery, editor, removal (`surface: studio`, `available`) | Full TS + Rust `tumblr-publish.rs` & `community_tumblr.rs` | Both inherit `Commercial` | `ES` `registry.json` omits `announcement_import` & `reconcile` present in `integrationStandard.ts` & CSV; creator-only policy enforced in Rust. |
| `INT-04` | DeviantArt | TS `deviantart-{labels,galleries}.ts` | Full TS Studio management, defaults, galleries, metadata jobs, comments, activity (`surface: studio`, `available`) | Full TS + Rust `external_accounts.rs`, `external_sync_deviantart*`, `community_deviantart*` | Both inherit `Commercial` (BP Fit=`Low` in CSV; preserve existing ops) | Implementation richer than CSV summary (galleries, default tags/labels preview/apply, Sta.sh, comment reply, activity dismiss). |
| `INT-05` | Ghost | TS `ghost-{client,content,snapshots}.ts` | Full TS HTTP + webhooks + diff/reconcile/images (`surface: studio`, `configuration_required`) | Full TS (`ghostIntegration.ts`, `DynamoGhostSnapshotRepository`) | Both inherit `Commercial` | `ES` `registry.json` says `api_only`, `integrationStandard.ts` says `studio`; `Commercial` is `studio`. |
| `INT-06` | Discord | TS `discord-{commerce,publishing}.ts` | Full TS Studio publishing, editor, forum replacement, channel commands (`surface: studio`, `available`, `workspace`) | Full TS + Rust `community_discord*`, `publication_reconciliation` | Both inherit `Commercial` | `ES` `registry.json` lists only `connect, publish`; `integrationStandard.ts` & CSV list 6 caps; supports separate webhook & bot grants. |
| `INT-07` | Flickr | TS `flickr-*` (7 modules) | Full TS OAuth1 + inventory + migration (`surface: studio`, `available`) | Full TS (`flickrIntegration.ts`, `DynamoFlickrRepository`) | NF has local SQLite `/studio/integrations/flickr/*` + `apps/web` JS; both inherit `Commercial` | `ES` `registry.json` says `api_only`; `integrationStandard.ts` & `Commercial` say `studio`. |
| `INT-08` | SmugMug | TS `smugmug-{contracts,gateway,migration}.ts` | Full TS OAuth1 + migration + outbound `publish` & `metadata-sync` (`surface: studio`, `pilot`) | Full TS (`app.ts`, `smugMugFactory.ts`, `DynamoSmugMugCredentialVault`) | NF has local SQLite `/studio/integrations/smugmug/*` + `apps/web` JS; both inherit `Commercial` | `Commercial` & `ES` already expose outbound `publish` & `metadata-sync` (`smugMugHttp.ts:39-40`), matching CSV; `ES` `registry.json` says `api_only`. |
| `INT-09` | YouTube | TS `youtube-upload.ts` | Full TS OAuth/sync/credentials + `RetainedYouTubePublishing` (`surface: studio`, `configuration_required`) | TS OAuth/sync/publish + Rust `external_accounts.rs` reads only (`external-sync.rs:447-449` rejects unmigrated jobs, including `youtube_upload`, via its generic fallback `"External provider execution is unavailable in this Rust worker"`, with no explicit `youtube_upload` branch) | Both inherit `Commercial` | `Commercial`/`ES` expose `/studio/integrations/youtube/credentials` (creator apps), whereas CSV specifies `Managed` hosted project pending review. |
| `INT-10` | Bluesky | TS `bluesky.ts`, `bluesky-announcement.ts` | Brokered announcement publishing (`isolated_broker`), no local JWKS endpoint (`surface: studio`) | TS + Rust `reference-api.rs` (`/oauth/bluesky/*`), `identity.rs`, `community_bluesky.rs` | Both inherit `Commercial` | `ES` hosts `/oauth/bluesky/{client-metadata.json,jwks.json}` in Rust; `Commercial` delegates to external `BLUESKY_OAUTH_SERVICE_URL`. |
| `INT-18` | Patreon | TS `patreon.ts`, `patreon-policy.ts`, `patreon-downloads.ts` | Full TS creator OAuth, patron link (`/me/patreon-link*`), campaigns/tiers, access groups, webhooks (`surface: studio`, `pilot`) | Full TS + Rust `patreon_webhook.rs` (`POST /webhooks/patreon`) | Both inherit `Commercial` (BP Fit=`Low` in CSV) | `ES` `registry.json` says `api_only`; `integrationStandard.ts` says `studio`; includes patron linking & downloads beyond CSV summary. |
| `INT-25` | SoundCloud | TS `soundcloud-*` (5 modules) | TS sync + comments + actions, `sourceAudioDownload: false`, guarded by `SOUNDCLOUD_ENABLED` (`surface: studio`, `configuration_required`) | Full TS + Rust `external_accounts.rs` reads + `external_sync_soundcloud*` | Both inherit `Commercial` | `ES` `registry.json` says `api_only`/`available`; `integrationStandard.ts` says `studio`/`configuration_required`. |
| `INT-27` | Instagram | TS `instagram.ts`, `instagram-provider.ts` | Full TS OAuth, webhooks, signed delivery URLs, sync, insights, publish (`surface: studio`, `pilot`) | Full TS + Rust `reference-api.rs` + `instagram_webhook.rs` | Both inherit `Commercial` (NF Fit=`Low` in CSV) | `integrationCapabilities.ts` declares `aiLabel.carouselPrecision: 'whole-carousel'`; gated by Meta review flags. |
| `INT-28` | Facebook Pages | TS `facebook.ts` -> `professional-publishing.ts` | `ProfessionalPublishing` (`/api/integrations/professional/*`), `literature` text/link only, `workspace` (`surface: studio`, `configuration_required`) | Absent from `registry.json`; `professionalPublishing.ts` is **`dev.ts`-only** (not in `hostedApplication.ts`) | Both inherit `Commercial` (NF Fit=`Low` in CSV) | Must wire into hosted deployment and support Page granular task checks. |
| `INT-30` | LinkedIn | TS `linkedin.ts` -> `professional-publishing.ts` | `ProfessionalPublishing` (`member_only` text/link; `integrationCapabilities.ts:93` notes org publishing unavailable) | Absent from `registry.json`; **`dev.ts`-only** (`linkedin_member` only) | NF `linkedinOrganizationPublishing: false`; BP `linkedinOrganizationPublishing: true` (`main.rs:63`) | Organization selection, role refresh, and Community Management scopes for `BP` are new Rust work. |

### 6.2 Extra Retained Providers & Placeholders (Outside the 36-Provider CSV — Preserve Existing Behavior)

- **Extra Retained (7):**
  - `bunny` (`Commercial` `bunnyHttp.ts` + `ES` `bunnyIntegration.ts` in `hostedApplication.ts`)
  - `fanvue` (`Commercial` `vimeoFanvueRuntime.ts` + `ES` `fanvueRouter.ts` & Rust `fanvue_webhook.rs`)
  - `reddit` (`Commercial` `redditIntegration.ts` + `ES` `dev.ts`-only `redditIntegration.ts` + `UB` `reddit.ts`)
  - `whatsapp` (`UB` `whatsapp.ts` / `persistentMessagingWorker.ts` + `NF` local `directMessaging.mjs` + `ES` `dev.ts`/`persistentServer.ts`)
  - `paypal` (`UB` `paypal-*.ts` + `POST /api/webhooks/paypal/:connectionId`)
  - `website-hosting` (`UB` `website-hosting-*.ts` + `Commercial` `retained-websites/*`)
  - `ubeeq-compatible` (`Commercial`/`ES` `surface: planned`, `capabilities: []` placeholder)
- **Catalog Placeholders (`ES` `integration-registry.json` & `integrationStandard.ts`):** `ES` also declares `surface: planned, capabilities: []` entries for the sibling products (`NF` and `BP`).

### 6.3 21 New Target Providers (`INT-11..17, 19..24, 26, 29, 31..36`) + Cross-Provider Scenario

- **Zero backend implementations** exist in `UB`, `Commercial`, `ES`, `NF`, or `BP` for:
  - P2 (`INT-11`–`INT-17`, `INT-19`–`INT-24`): Mastodon, Google Drive, Dropbox, Notion, Webflow, Blogger, PeerTube, Telegram, Kit, Mailchimp, OneDrive, Shopify, Box.
  - P3 (`INT-26`, `INT-29`, `INT-31`, `INT-32`): Pinterest, Threads, TikTok, Slack.
  - P4 (`INT-33`–`INT-36`): Pixelfed, Micro.blog, Fourthwall, Transistor (+ consented Fourthwall-to-Transistor scenario).
- *(Note: `UB` `packages/studio-ui/src/views/ConnectorsView.tsx:14-34` and `packages/ui/src/gallery-link-platforms.ts` list UI labels/links for `tiktok`, `threads`, `pinterest`, `mastodon` only as passive catalog/profile-link metadata, with zero backend routes or adapters.)*

---

## 7. Verified Baseline Commands & Cross-Worktree Linking Strategy (M1b–M2+)

### 7.1 Baseline Verification Summary
- **`UB` (`ubeeq-rust-integrations`):**
  - Node/TS: `npm ci && npm run check:licenses && npm run check:public-boundary && npm run check:package-boundaries && npm run check:adapter-contracts && npm run build && npm test` -> **PASS** (includes `test:backend-parity` and `verify:backend-parity`).
  - Rust: 18 of 19 `Cargo.toml` manifests (`git ls-files '*Cargo.toml'`) pass `cargo +1.100.0 fmt --check` and `clippy --locked --all-targets -- -D warnings`; all 19 manifests pass `cargo +1.100.0 test --locked` (including `migration-control-rust --features worker`; `rust/adapters/media-ffmpeg` `cancellation_kills_the_started_native_process` passed 40/40 standalone after a transient parallel-load race). `deployments/aws-serverless/migration-control-rust` has 1 pre-existing `fmt --check` diff and 4 pre-existing `clippy` lints (`dead_code`, `collapsible_if`, `too_many_arguments`, `chunks_exact_to_as_chunks`).
- **`Commercial` (`ubeeq-commercial-rust-integrations`):**
  - Rust (`packages/api-runtime/rust`): `cargo +1.100.0 fmt --check` **PASS**; `cargo +1.100.0 test --locked --offline` **PASS** (112 lib + 1 provisioning, plus `issues_a_node_compatible_conditional_direct_capability` with `AWS_LAMBDA_FUNCTION_NAME=offline-test _X_AMZN_TRACE_ID=...`); pre-existing `cargo +1.100.0 clippy --all-targets -- -D warnings` fails on 32/35 lints in legacy modules (CI workflow runs `test --locked` only).
  - Node/TS: Requires `UBEEQ_SOURCE_DIR` pointing to a clean built `UB` checkout matching `ubeeq-compatibility.json` (`3462a35e` on baseline; updated to `ubeeq-rust-integrations` committed `HEAD` when advancing pins).
- **`ES` (`Product-ES` worktree):**
  - Rust: `cognito-custom-message` and `paypal-sandbox-receiver` pass `fmt --check`, `clippy --all-targets -- -D warnings`, and `test --locked --offline`. `deploy/regional-canaries/rust` passes `cargo +1.100.0 test --locked --offline` (all lib/bin/integration tests; `--bin reference-api external_accounts` executes the 14 `external_accounts` unit tests; DynamoDB Local tests skip cleanly without `DYNAMODB_LOCAL_ENDPOINT`) and `regional_upload` with Lambda trace env vars; `regional-canaries` has pre-existing `fmt --check` diffs on 4 files and pre-existing `clippy --all-targets -- -D warnings` lints.
  - Node/TS: `verify:parity` checks `migration/parity-inventory.json` (1,381 baseline files); `prepare:ubeeq` (`3462a35e`) & `prepare:commercial` (`1a0dc339`) require clean built sources matching `*-compatibility.json`; serial Jest (`NODE_ENV=test npm test --workspace @<es>/api`) runs unit tests.
- **`NF` (`Product-NF` worktree):**
  - Rust (`apps/api/rust`): `clippy --locked --offline --all-targets -- -D warnings` **PASS**; `test --locked --offline` **PASS** (11 tests); pre-existing `fmt --check` differs on `<nf>-image-worker.rs` and `<nf>-provisioning.rs` (CI runs `test --locked` only).
  - Node/TS: `prepare:commercial` (`1a0dc339`) & `verify:*` require clean built sources matching `*-compatibility.json`.
- **`BP` (`Product-BP` worktree):**
  - Rust (`apps/api/rust`): `clippy --locked --offline --all-targets -- -D warnings` **PASS**; `test --locked --offline` **PASS** (10 tests); pre-existing `fmt --check` differs on `main.rs`, `<bp>-image-worker.rs`, `<bp>-provisioning.rs`.
  - Node/TS: Both `prepare:ubeeq` (`2c45eaa7`) and `prepare:commercial` (`d4095d4a`) strictly enforce `git rev-parse HEAD` & clean trees.

### 7.2 Cross-Worktree Linking Strategy for M1b–M2+ (No Global Config Mutations, No GitHub Pushes)
1. **Node/TS Workspace Linking:**
   - Never mutate `~/.gitconfig-other` or `~/.cargo/config.toml` globally.
   - Because `prepare:ubeeq`, `prepare:commercial`, `verify:ubeeq`, and `verify:commercial` enforce `git rev-parse HEAD === compatibility.ref` and clean `git status` on the symlinked source directories (`ubeeq/`, `commercial/`), M2+ cross-worktree integration must:
     1. Commit and `npm run build` in `ubeeq-rust-integrations` first.
     2. In `ubeeq-commercial-rust-integrations`, update `ubeeq-compatibility.json` (`ref`, `targetCommit`, `verifiedCommit`) to `ubeeq-rust-integrations`'s clean commit SHA, run `UBEEQ_SOURCE_DIR=/Users/reganwolfrom/workspace/_other/ubeeq-rust-integrations npm run prepare:ubeeq`, build, and commit.
     3. In `ES`, `NF`, `BP` worktrees, update `ubeeq-compatibility.json` and `commercial-compatibility.json` to those clean commit SHAs and pass `UBEEQ_SOURCE_DIR` / `COMMERCIAL_SOURCE_DIR` to `prepare:ubeeq` / `prepare:commercial`.
   - Always keep `ubeeq/`, `commercial/`, `node_modules/`, and `target/` untracked/gitignored (never commit symlinks or build artifacts).
   - **External `CARGO_TARGET_DIR` Rule (Mandatory for Clean `UBEEQ_SOURCE_DIR`):** Crates in `ubeeq-rust-integrations` (`rust/{adapters,integrations/*,packages}/*`) and `ES` (`deploy/*/rust`) do not ignore nested `target/` directories in `.gitignore`, and `verify:ubeeq` (`verify-pinned-source.mjs:32`) rejects any non-empty `git status --porcelain --untracked-files=normal` on `UBEEQ_SOURCE_DIR`. Therefore, whenever running `cargo` (`test`, `clippy`, `build`, etc.) in `ubeeq-rust-integrations`, `ES`, or any crate lacking `target/` in `.gitignore`, ALWAYS set `CARGO_TARGET_DIR` to a temporary directory outside the worktree (e.g. `CARGO_TARGET_DIR=$(mktemp -d)`) and remove that temporary directory afterward so `git status --porcelain --untracked-files=normal` remains 100% empty.
2. **Cargo Crate Linking (`integration-contracts`, `integration-runtime`, `integrations/*`):**
   - Existing pins in `Commercial` / `ES` / `NF` / `BP` (`rev = "289c6a8..."`, `"0fee1e2..."`, `"3b29d2d..."`, `"7766403..."`, `"4cc0c41..."`, `"1d9d72c..."`) are cached in `~/.cargo/git/db/` and build offline with `--locked --offline`.
   - When `Commercial`, `ES`, `NF`, and `BP` add or upgrade dependencies on new local crates in `ubeeq-rust-integrations` / `ubeeq-commercial-rust-integrations` before GitHub push, `[patch."https://github.com/ubeeq-inc/ubeeq.git"]` alone cannot resolve crates absent from the historical remote rev; instead, use either:
     - **Option A (Recommended for `Commercial` + hosts):** Use `file:///Users/reganwolfrom/workspace/_other/ubeeq-rust-integrations` / `file:///Users/reganwolfrom/workspace/_other/ubeeq-commercial-rust-integrations` in worktree-local `git -c url."file://...".insteadOf="https://github.com/ubeeq-inc/..."` (matching NF CI's `.github/workflows/rust-standalone-api.yml` pattern!) with `CARGO_NET_GIT_FETCH_WITH_CLI=true` and `rev = "<clean-worktree-commit-sha>"` in `Cargo.toml` + `Cargo.lock`; OR
     - **Option B:** Temporary worktree-local `path = "..."` overrides in `Cargo.toml` (with updated `Cargo.lock`) during local iteration, converted to pinned commit `rev`s before merge.
3. **Manifest & Parity Guards:**
   - In `UB`, `docs/`, `migration/`, and `packages/*/test/` do not trigger `verify:backend-parity`; whenever `packages/*/src` or `package*.json` changes in M1c/M2+, refresh `migration/backend-parity.json`. Always run `npm run check:public-boundary` and `npm run check:licenses` (new crates/packages require MIT `LICENSE`).
   - In `ES` and `NF`, `migration/parity-inventory.json` (`verify:parity`) hashes 1,381+ listed files; adding new files under `migration/` or `apps/api/test/fixtures/` preserves baseline hashes, while modifying any listed file requires recording an explicit adaptation.
