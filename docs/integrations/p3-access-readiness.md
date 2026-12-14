# P3 Conditional Integrations — Access & App-Review Readiness Specification

Status: Planning & Fixture Readiness Reference (R0–R5)
Scope: P3 Conditional Providers (`INT-25` through `INT-32`) across `UB`, `Commercial`, `ES`, `NF`, and `BP`

---

## 1. Strict Non-Authorization Guardrail (R5 Compliance)

**HARD PROHIBITION:** Engineering, testing, and documentation milestones under R0–R5 operate strictly against local fixtures, mocks, and pre-existing credentials explicitly authorized for local read-only verification. Until explicit written operator authorization is granted outside this repository:

1. **Zero external applications:** Do NOT register new developer apps, request new API products/tiers, or submit App Review forms on any external provider portal.
2. **Zero external postings:** Do NOT dispatch live posts, uploads, pins, messages, or webhooks to external provider accounts outside explicitly approved isolated pilot runs (`SC-01` deliberate private upload only when authorized).
3. **Zero infrastructure deployments or changes:** Do NOT deploy Lambdas, API Gateways, webhook endpoints, DNS records, or secret-manager changes to hosted environments.
4. **Zero purchases:** Do NOT purchase subscriptions, business verifications, domains, or paid developer plans (e.g., SoundCloud Artist Pro).

All eight P3 adapters MUST be developed and verified against deterministic HTTP/fixture doubles (`m1b/INT-25..INT-32`) while access-review artifacts are prepared offline.

---

## 2. Summary Matrix: Ownership, Registration Modes, and Product Applicability

| ID | Provider | Slug | Registration Mode | Own-App Policy | Current Code State | `UB` | `ES` | `NF` | `BP` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `INT-25` | SoundCloud | `soundcloud` | `creator_own_app` (`Own`) | `Pilot app` (Paid plan on hosted; `UB` local allowed) | Partial TS (`packages/integrations`) + `ES` Rust upload lambda | `Useful` | `High` | `High` (5-stage gate) | `Useful` (org gate) |
| `INT-26` | Pinterest | `pinterest` | `managed_ubeeq_app` (`Managed`) | `Hold` | UI stub only | `Useful` | `High` | `Useful` (5-stage gate) | `High` |
| `INT-27` | Instagram | `instagram` | `managed_ubeeq_app` (`Managed`) | `Hold` | TS OAuth/delivery (`Commercial`/`ES`) + Rust webhook (`ES`) | `Useful` | `Useful` | `Low` (`EXC-INT-27-NF`) | `High` |
| `INT-28` | Facebook Pages | `facebook_pages` | `managed_ubeeq_app` (`Managed`) | `Hold` | TS (`Commercial` + `ES` `dev.ts`-only) | `Useful` | `Useful` (`dev.ts`-only) | `Low` (`EXC-INT-28-NF`) | `High` |
| `INT-29` | Threads | `threads` | `managed_ubeeq_app` (`Managed`) | `Hold` | UI stub only | `Useful` | `High` | `Low` (`EXC-INT-29-NF`) | `High` |
| `INT-30` | LinkedIn | `linkedin` | `managed_ubeeq_app` (`Managed`) | `Hold` | TS member-only (`Commercial` + `ES` `dev.ts`-only); no org publish | `Useful` | `Useful` (`dev.ts`-only; org `Excluded`) | `Low` (`EXC-INT-30-NF`; org `Excluded`) | `High` (org scopes required) |
| `INT-31` | TikTok | `tiktok` | `managed_ubeeq_app` (`Managed`) | `Hold` | UI stub only | `Useful` (inbox only) | `High` (inbox only) | `Useful` (inbox only; 5-stage gate) | `High` (inbox only) |
| `INT-32` | Slack | `slack` | `managed_ubeeq_app` (`Managed`) | `Hold` | None | `Useful` | `Useful` | `Low` (`EXC-INT-32-NF`) | `High` (non-authoritative notices) |

### Cross-Product Policy Rules
- **`UB` / `Commercial`:** Self-hosted (`UB`) exposes capability contracts with `creator_own_app` enabled locally where permitted; `Commercial` enforces `EXC-INT-30-COMMERCIAL-ORG-PUBLISH` (`linkedinOrganizationPublishing: false`), `EXC-INT-25-*-SOURCE_AUDIO_DOWNLOAD`, and `EXC-INT-31-*-DIRECT_POST`.
- **`ES`:** `INT-28` and `INT-30` are wired only in `dev.ts` (`hostedApplication.ts` omits `professionalService`); `INT-30.organization_publish` is `Excluded` (`EXC-INT-30-ES-ORG-PUBLISH`). `INT-27` enforces public-safe rating/content filtering (`instagram_public_safe`).
- **`NF`:** `INT-27`, `INT-28`, `INT-29`, `INT-30`, and `INT-32` are `Fit=Low` with `reason_category="product_exclusion"` (`EXC-INT-27-NF`, `EXC-INT-28-NF`, `EXC-INT-29-NF`, `EXC-INT-30-NF`, `EXC-INT-32-NF`); existing legacy paths remain behind `NF` 5-stage adult-assurance gates (`invite_only`, `discovery: false`, `manual_settlement`) until explicitly approved or permanently excluded. `INT-25` is `Fit=High` behind the 5-stage `NF` gate, while `INT-26` and `INT-31` are `Fit=Useful` behind the 5-stage `NF` gate.
- **`BP`:** All P3 providers except `INT-25` (`Useful`) are `Fit=High`. Every `BP` publication path enforces brand-safety + **fail-closed organization approval** (`is_organization_publication`, `organization_approval_required`, `publication_approved_by_admin === true`; missing context returns `ORGANIZATION_APPROVAL_CONTEXT_UNAVAILABLE`, unapproved returns `ORGANIZATION_APPROVAL_REQUIRED`). `INT-30` requires `linkedinOrganizationPublishing: true` and Community Management API approval.

---

## 3. Shared Ingress, Callback, and Webhook Security Requirements

1. **Creator API Surface:** All P3 operations mount under `/v1/creators/{creatorId}/integrations/...` with immutable `approval` bound to `organizationId` (for `BP`), `creatorId`, `workId`, `workRevision`, `assetVersions`, `destination`, `app`, and `audience`.
2. **OAuth State & PKCE:** Single-use expiring `state` bound to `actor`, `tenant`, `creator`, `issuer`, `callback`, `configurationFingerprint`, and `scopes`. PKCE `S256` mandatory where supported (`INT-25`, `INT-26`, `INT-31`). Never auto-rebind a changed remote identity.
3. **Raw-Body Webhook Verification:** Webhook ingress routes (`/webhooks/{provider}`) MUST read and preserve raw request bytes (enforce max body size, e.g. 10 MiB) prior to JSON parsing so HMAC signatures validate against exact wire bytes.
4. **Credential Storage & Redaction:** Tokens encrypted at rest (`v1.` AES-256-GCM envelope); no raw tokens, client secrets, or signed delivery links in receipts, logs, or acceptance evidence.

---

## 4. Provider-by-Provider Readiness Specifications

### 4.1 `INT-25` — SoundCloud (`soundcloud`)
- **Mode & Ownership:** `creator_own_app` (`Own` / `Pilot app`). Minimum plans on hosted products: `STARTER` / `PRO` (`requires_paid_plan_for_own_app: true` on `ES`/`NF`/`BP`; `false` on `UB`). Never share or reuse pilot app secrets across products.
- **OAuth & API Endpoints:**
  - Authorize: `https://secure.soundcloud.com/authorize` (OAuth 2.1 + mandatory PKCE `S256`).
  - Token: `https://secure.soundcloud.com/oauth/token` (Authorization: `OAuth <accessToken>` on `https://api.soundcloud.com`).
  - Token lifecycle: Access tokens expire (~1h) with single-use rotating refresh tokens (note: legacy OpenAPI fixtures list `"non-expiring"`, `"upload"`, `"comments"` in `required_scopes`; runtime must implement refresh rotation).
- **Callback & Webhook:**
  - Callback route: `GET /oauth/integrations/soundcloud/callback` (legacy: `GET /integrations/soundcloud/callback`, gated by `SOUNDCLOUD_ENABLED=true`).
  - Webhook: None required for P3 upload/reconcile.
- **App Registration & Pilot Checklist:**
  - Confirm Artist Pro eligibility on the **existing** operator app registration (no new purchase under R5).
  - Authorize the separate test account independently of the operator's app-owner account; confirm zero cross-product secret reuse.
  - Validate `POST https://api.soundcloud.com/tracks` multipart upload (`track[asset_data]`, `sharing=private` by default) and `soundcloud:tracks:{digits}` URN reconciliation.
- **Product Invariants & Exclusions:**
  - `sourceAudioDownload: false` (`EXC-INT-25-{UB,ES,NF,BP}-SOURCE_AUDIO_DOWNLOAD`; `source_audio_download` is `Excluded` across all products). Never cache or expose downloadable source audio outside licensed scope.
  - Deliberate private upload only in pilot verification (`SC-01`).

### 4.2 `INT-26` — Pinterest (`pinterest`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`).
- **OAuth & Scopes:**
  - API v5 OAuth 2.0 + PKCE (`S256`).
  - Required scopes: `boards:read`, `pins:write` (minimum); add `boards:write` only if board creation is exposed. Requesting unused scopes triggers App Review rejection.
- **Callback & Webhook:**
  - Callback: `/oauth/integrations/pinterest/callback` (HTTPS exact URI registered in developer portal).
  - Webhook: Not required for Pin publish/reconcile.
- **Access Tiers & App Review Checklist:**
  - **Trial Access (Default):** Sandbox-only; Pins/boards created via API are visible **only to the authenticating creator** (~1,000 requests/day). **Invariant:** Trial artifacts MUST be tagged as `sandbox` and MUST NEVER count as public production evidence.
  - **Standard Access (Production):** Requires Pinterest App Review:
    - Verified domain with publicly accessible Privacy Policy & Terms URLs detailing Pinterest token/data handling.
    - Unedited screen recording showing end-to-end OAuth consent (`boards:read`, `pins:write`), board/section selection, and live `POST /v5/pins` creation (image, alt text, link) from UI.
- **Product Invariants:**
  - Bind selected `board_id`, optional `section_id`, and detected access tier (`trial` vs `standard`) on the connection record.
  - Enforce `NF` 5-stage gate (`NF`), `BP` org approval gate (`BP`).

### 4.3 `INT-27` — Instagram (`instagram`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`).
- **OAuth & Scopes:**
  - Authorize: `https://www.facebook.com/{apiVersion}/dialog/oauth`.
  - Required scopes: `instagram_basic`, `instagram_content_publish`, `pages_show_list`.
  - Identity check: `GET /me/accounts?fields=instagram_business_account{id,username,account_type}`; MUST reject personal accounts (`UNSUPPORTED_ACCOUNT_TYPE`), allowing only `BUSINESS` or `CREATOR`.
- **Callback, Media Delivery & Webhook:**
  - OAuth callback: `GET /oauth/integrations/instagram/callback` (legacy: `GET (/api)?/integrations/instagram/oauth/callback`) with HS256-signed single-use `state` and `configurationFingerprint` binding.
  - Signed public media delivery URL: `GET (/api)?/integrations/instagram/delivery/:publicationId/:slot/:capability` (`INSTAGRAM_DELIVERY_BASE_URL` MUST start with `https://`; HMAC-SHA256 signed with `INSTAGRAM_DELIVERY_SECRET`).
  - Webhook ingress: `GET/HEAD /webhooks/instagram` (`hub.mode=subscribe`, verify `hub.verify_token` against `INSTAGRAM_WEBHOOK_VERIFY_TOKEN`, return `hub.challenge`); `POST /webhooks/instagram` (raw body <= 10 MiB, verify `x-hub-signature-256: sha256=...` HMAC-SHA256 with `INSTAGRAM_APP_SECRET`, reject `entry[].time` outside 24h replay window, deduplicate via `instagram-webhook:{tenant}`).
  - Config gate: `INSTAGRAM_APP_REVIEW_COMPLETE=true`.
- **Meta App Review Checklist:**
  - Completed **Meta Business Verification** on Business Portfolio.
  - Live public Privacy Policy URL, Data Deletion Callback/URL, and 1024x1024 app icon in App Settings > Basic.
  - Friction-free Meta reviewer test account (no MFA/OTP/paywall loops).
  - At least 1 successful live API call per requested permission within 30 days prior to submission.
  - Unedited English screencast showing: OAuth dialog with requested scopes -> Facebook Page / linked IG Professional account selection -> media upload/publish -> live verification on IG profile.
- **Product Invariants:**
  - Media limits: JPEG <= 8 MiB, MP4 <= 100 MiB, Reel <= 900s, Story <= 60s, aspect ratio `0.8..1.91`, carousel 2..10 items, caption <= 2200 chars.
  - Two-step container publishing (`POST /{accountId}/media`, poll `GET /{containerId}?fields=status_code`, `POST /{accountId}/media_publish`); reconcile expired containers before retry.
  - `aiLabel.carouselPrecision: 'whole-carousel'`: `is_ai_generated` may be set ONLY on the top-level carousel/single container and MUST be omitted on `is_carousel_item=true` child containers.
  - `ES` enforces public-safe policy profile (`instagram_public_safe`); `NF` is `Fit=Low` (`EXC-INT-27-NF`); `BP` enforces org approval gate.

### 4.4 `INT-28` — Facebook Pages (`facebook_pages`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`, `ownerModel: "workspace"`).
- **OAuth & Scopes:**
  - Authorize: `https://www.facebook.com/{graphApiVersion}/dialog/oauth`.
  - Required scopes: `pages_show_list`, `pages_read_engagement`, `pages_manage_posts`.
  - Token verification: `GET /debug_token?input_token=...` with app token (`{appId}|{appSecret}`), validating `is_valid === true`, `app_id`, `type === 'USER'`, all required scopes present, and unexpired `expires_at` / `data_access_expires_at`.
  - Page resolution: `GET /me/accounts?fields=id,name,access_token,tasks&limit=100`; filter strictly to Pages whose `tasks` include `CREATE_CONTENT` or `MANAGE`. Bind the **Page access token** to the selected Page (`facebook_page`).
- **Callback & Webhook:**
  - OAuth callback: `/oauth/integrations/facebook_pages/callback` (legacy `/api/integrations/professional/*`).
  - Webhook (if subscribed to `feed`/page events): same Meta `x-hub-signature-256` raw-body verification and `hub.verify_token` handshake as `INT-27`.
  - Config gates: `PROFESSIONAL_PUBLISHING_ENABLED`, `PROFESSIONAL_APPLICATION_DEPLOYMENT_ID`, `FACEBOOK_PUBLISHING_APPROVED`, `FACEBOOK_APP_ID`, `FACEBOOK_APP_SECRET`, `FACEBOOK_GRAPH_API_VERSION`.
- **Meta App Review Checklist:**
  - Same Meta Business Verification, Privacy Policy / Data Deletion URL, 1024x1024 icon, 30-day live API call, and friction-free reviewer credentials as `INT-27`.
  - Unedited English screencast showing OAuth (`pages_show_list`, `pages_read_engagement`, `pages_manage_posts`), Page picker with permission check, `POST /{pageId}/feed` or `POST /{pageId}/photos` execution, and post appearing on the target Facebook Page.
- **Product Invariants:**
  - **No personal identity substitution:** Never publish to a personal profile/timeline; block queued releases immediately if Page `tasks` (`CREATE_CONTENT`/`MANAGE`) are lost before dispatch.
  - `ES` current gap: mounted in `dev.ts`-only (`hostedApplication.ts` omits `professionalService`); hosted runtime wiring required in R2/R4.
  - `NF` is `Fit=Low` (`EXC-INT-28-NF`). `BP` enforces org approval gate.

### 4.5 `INT-29` — Threads (`threads`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`).
- **OAuth & Scopes:**
  - **Separate OAuth grant mandatory:** Uses `https://threads.net/oauth/authorize` and `POST https://graph.threads.net/oauth/access_token` (1h short-lived token exchanged for 60d long-lived token). **Facebook or Instagram OAuth grants MUST NOT satisfy Threads.**
  - Required scopes: `threads_basic`, `threads_content_publish`.
- **Callback & Webhook:**
  - OAuth callback: `/oauth/integrations/threads/callback` (exact HTTPS redirect URI configured on the Meta App's Threads use case).
  - Webhook (if enabled for replies/mentions): Callback URL + Verify Token handshake, raw-body `x-hub-signature-256` verification.
- **Meta App Review Checklist:**
  - Meta App configured with **Threads API use case** + Business Verification (for live/external users).
  - Public Privacy Policy & Data Deletion URLs, reviewer test account (role-free live test once approved; Tester/Developer role during dev), and screencast demonstrating Threads OAuth consent (`threads_basic`, `threads_content_publish`), container creation, status polling, and published Thread visibility.
- **Product Invariants:**
  - Two-step container publish flow (`create` container -> poll container status -> explicit `publish` call); repeat confirm MUST reconcile and return a single receipt without duplicate posts.
  - `NF` is `Fit=Low` (`EXC-INT-29-NF`); `BP` enforces org approval gate.

### 4.6 `INT-30` — LinkedIn (`linkedin`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`, `ownerModel: "workspace"`).
- **OAuth & Scopes:**
  - Current member-only scopes: `openid`, `profile`, `w_member_social` (`auth_type === '3L'` verified via `POST https://www.linkedin.com/oauth/v2/introspectToken`, profile via `GET https://api.linkedin.com/v2/userinfo`).
  - Required `BP` organization scopes (Community Management API): `w_organization_social`, `rw_organization_admin` (plus member scopes where member publish is also offered, kept strictly separated).
  - Publish API: `POST https://api.linkedin.com/rest/posts` with `LinkedIn-Version: YYYYMM` (`LINKEDIN_API_VERSION`) and `X-Restli-Protocol-Version: 2.0.0`, `author: urn:li:person:{id}` vs `urn:li:organization:{id}`.
  - Token lifespan: ~60 days; standard tiers do not issue programmatic refresh tokens -> track expiry and prompt re-authentication cleanly.
- **Callback & Webhook:**
  - OAuth callback: `/oauth/integrations/linkedin/callback` (legacy `/api/integrations/professional/*`).
  - Webhook: Not required for P3 publish; organization role verification uses live API check (`organizationAuthorizations` / admin role refresh).
- **LinkedIn App Review Checklist (Community Management API for `BP`):**
  - Application MUST be submitted by a registered legal entity (corporate domain, business website, Privacy Policy URL) where the submitting LinkedIn member is a verified **Super Administrator** of the test Company Page.
  - Request **Community Management API** product in LinkedIn Developer Portal:
    1. **Development Tier:** Detailed use-case & data-handling form review (strict daily rate caps).
    2. **Standard Tier:** Secondary review + screencast demonstrating OAuth consent (`w_organization_social`, `rw_organization_admin`), organization selection, admin role verification, and live Company Page post creation.
- **Product Invariants & Exclusions:**
  - **Strict `member_publish` vs `organization_publish` isolation:** A member-only token (`w_member_social`) MUST fail an organization dispatch even after an editor approves it.
  - `Commercial`, `ES`, `NF`: `linkedinOrganizationPublishing: false` -> `organization_publish` is `Excluded` (`EXC-INT-30-COMMERCIAL-ORG-PUBLISH`, `EXC-INT-30-ES-ORG-PUBLISH`, `EXC-INT-30-NF-ORG-PUBLISH`). `ES` is `dev.ts`-only today; `NF` is `Fit=Low` (`EXC-INT-30-NF`).
  - `BP`: Requires `linkedinOrganizationPublishing: true`, organization picker, role refresh, and fail-closed org admin approval gate (`ORGANIZATION_APPROVAL_CONTEXT_UNAVAILABLE` / `ORGANIZATION_APPROVAL_REQUIRED`).

### 4.7 `INT-31` — TikTok (`tiktok`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`).
- **OAuth & Scopes:**
  - TikTok Login Kit / Content Posting API OAuth 2.0 + PKCE (`S256`).
  - Required scope: **`video.upload` ONLY** (Inbox Handoff / Draft Upload via `/v2/post/publish/inbox/video/init/`).
  - **Explicitly Excluded Scope:** `video.publish` (Direct Post `/v2/post/publish/video/init/`). `INT-31-{UB,ES,NF,BP}.direct_post` is `Excluded` (`EXC-INT-31-*-DIRECT_POST`).
- **Callback & Webhook:**
  - OAuth callback: `/oauth/integrations/tiktok/callback`.
  - Webhook: Optional status webhook (verify TikTok webhook signature if subscribed) + status polling on publish `publish_id`.
- **TikTok App Review Checklist (`video.upload`):**
  - Stage 1 App Review in TikTok Developer Portal: verified website URL with **Privacy Policy and Terms of Service links visible directly on the landing page**, app icon, description, and screencast showing OAuth (`video.upload`), rights/creator confirmation, and inbox upload completion.
  - By keeping Direct Post `Excluded`, the integration avoids Stage 2 Direct Post UX compliance audit (which otherwise restricts un-audited apps to `SELF_ONLY` across <= 5 private accounts).
- **Product Invariants:**
  - Enforce explicit rights confirmation and creator confirmation before upload.
  - Track `upload_id` and `handoff_id` (`publish_id`); terminal local outcome MUST be **`handed_off` only** — NEVER report public publication success without separate external evidence.
  - Rate limit awareness: TikTok enforces ~5 pending inbox uploads per creator per 24h.
  - `NF` enforces 5-stage adult-assurance gate; `BP` enforces org approval gate.

### 4.8 `INT-32` — Slack (`slack`)
- **Mode & Ownership:** `managed_ubeeq_app` (`Managed` / `Hold`).
- **OAuth & Scopes:**
  - Slack OAuth v2 (`https://slack.com/oauth/v2/authorize` -> `https://slack.com/api/oauth.v2.access`).
  - Required bot scopes: `chat:write`, `channels:read` (use `chat.postMessage` via Web API; omit `incoming-webhook` unless legacy single-channel webhook fallback is explicitly required).
- **Callback & Webhook:**
  - OAuth callback: `/oauth/integrations/slack/callback`.
  - Events / Interactivity Request URL (if enabled): MUST verify `x-slack-signature` (`v0=HMAC_SHA256("v0:" + x-slack-request-timestamp + ":" + raw_body, SLACK_SIGNING_SECRET)`) using raw bytes and reject timestamps older than 5 minutes.
- **Slack App Distribution Checklist:**
  - Enable Public Distribution in Slack App settings (for multi-workspace customer installs), configure OAuth redirect URLs, minimal scopes (`chat:write`, `channels:read`), Privacy Policy, support contact, and Slack App Marketplace review checklist (if listed publicly).
  - Note: Adding scopes requires workspace re-installation to refresh bot token scopes.
- **Product Invariants:**
  - **Inspect `ok: false` inside HTTP `200 OK`:** Slack Web API returns HTTP 200 for application errors (`missing_scope`, `invalid_auth`, `not_in_channel`, `channel_not_found`); adapter MUST parse JSON `ok === true` before treating any dispatch as succeeded (and respect `HTTP 429` `Retry-After`).
  - **Non-authoritative release rule (`BP-01`):** Slack messages, replies, or emoji reactions MUST NEVER satisfy `BP` organization release approval (`publication_approved_by_admin` can only be set by an authenticated workspace Owner/Admin inside the platform's own approval endpoint).
  - `NF` is `Fit=Low` (`EXC-INT-32-NF`).

---

## 5. Offline Readiness Artifacts to Prepare Before Any Portal Submission

While R5 prohibits external submissions, operators and engineers can prepare the following local artifacts now:
1. Public Privacy Policy & Data Deletion URL draft templates (per product `UB`, `ES`, `NF`, `BP`, never referencing other product brands).
2. Permission justification copy matching exact scopes above (`INT-26`..`INT-32`).
3. Reviewer test-account runbook (no MFA/paywall friction, isolated tenant/workspace, zero shared secrets).
4. Screencast storyboards matching exact UI flows (`connect` -> `list_destinations` -> `preview` -> `approval` -> `publish` / `handed_off` -> `receipt_and_activity`).
5. Business entity verification document checklist (for Meta Business Manager and LinkedIn Community Management API).
