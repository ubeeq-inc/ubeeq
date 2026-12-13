# M1b Operation-Level Expansion, Outcome Ledger & Capability Manifests (`UB`, `Commercial`, `ES`, `NF`, `BP`)

> **Public Boundary Note:** This shared design and inventory record lives in `ubeeq` and uses canonical product codes (`UB`, `Commercial`, `ES`, `NF`, `BP`) rather than proprietary hosted product brand names.

## 1. Canonical Artifacts in `ubeeq`

- **Shared Brand-Neutral Schema & Validators:** `packages/extension-sdk/src/capability-manifest.ts` (exported via `@ubeeq/extension-sdk`).
  - Enforces `defaultNewOperationState === "off"`, `customer_enabled === false` unless qualified with non-empty `qualification_evidence`, `operator_visible === true` for all declared/blocked/excluded operations, full `CapabilityExceptionRecord` validation (`reason_category`, `owner`, `evidence`, `revisit_condition`, `affected_operation`), all 36 target providers (`INT-01`–`INT-36`), all 7 extra retained providers, and all 29 `Potential` roadmap providers (ranks 37–65) retained unpromoted.
- **144-Row Operation-Level Expansion:** `migration/fixtures/integrations/operation-expansion-144.json`
  - Expands all 144 rows (`INT-01-UB`..`INT-36-BP`, 36 target providers × 4 products) across the full integration lifecycle (`provider_discovery`, `application_admin`, `connection_setup`, `destination_discovery`, `inventory_snapshot`, `import_items`, `preview`, `approval`, `execute_operation`, `job_control`, `receipt_and_activity`, `webhook_ingress`, `disconnect_cleanup`) plus all mapped legacy capabilities and the `P4-SCENARIO-FOURTHWALL-TRANSISTOR` cross-provider scenario.
  - Records all 6 logical persistence records (`registration_authorization_binding`, `inventory_source_mapping`, `intent_and_approval`, `attempt_outbox_lease`, `receipt_and_event_inbox`, `membership_projection`), legacy persistence tables (`integrationAccounts`, `integrationJobs`, `integration_holds`, per-provider SQLite/DynamoDB tables), `required_authority` (always enforcing `discovery: false` and `challenges: false`), `current_rust_status`, `missing_behavior`, and Puddle Almanac fixture bindings (`R01`–`R06`, `KIT-01`..`END-01`, `APP-01`–`APP-08`).
- **Outcome Status Ledger:** `migration/fixtures/integrations/outcome-ledger.json`
  - Tracks all 144 row-level rollup statuses (initially `Unassessed`) plus 29 operation-level `Excluded` entries (TikTok Direct Post, Mailchimp send/schedule, Kit send/schedule, Patreon post publishing, Ghost newsletter send, SoundCloud source audio download, Tumblr managed app connect, and `ES`/`NF` LinkedIn organization publish).
- **`UB` Capability Manifests:**
  - `manifests/ub-self-hosted.capability-manifest.json` (`deployment_kind: "self_hosted"`, `billing_independent: true`, independent of hosted commercial plans/billing).
  - `manifests/ub-reference.capability-manifest.json` (`deployment_kind: "reference"`, `billing_independent: true`).

## 2. Distribution & All 17 `Low` / `Unrated` Rows

- **Total Rows:** 144 (`P1`: 40, `P2`: 56, `P3`: 32, `P4`: 16; 36 per product `UB`, `ES`, `NF`, `BP`).
- **Fit Breakdown:** `High`: 82 (`UB`: 16, `ES`: 30, `NF`: 14, `BP`: 22), `Useful`: 45 (`UB`: 18, `ES`: 6, `NF`: 12, `BP`: 9), `Low`: 11 (`NF`: 9, `BP`: 2), `Unrated`: 6 (`UB`: 2, `NF`: 1, `BP`: 3).
- **11 `Low`-Fit Rows (existing operations preserved behind host policy gates + explicit exception metadata):**
  - `BP`: `INT-04-BP` (DeviantArt), `INT-18-BP` (Patreon) — preserved behind `BP` brand-safety and fail-closed org approval gates.
  - `NF`: `INT-16-NF` (Blogger), `INT-20-NF` (Kit), `INT-21-NF` (Mailchimp), `INT-23-NF` (Shopify), `INT-27-NF` (Instagram), `INT-28-NF` (Facebook Pages), `INT-29-NF` (Threads), `INT-30-NF` (LinkedIn — member-only preserved; organization publishing excluded), `INT-32-NF` (Slack).
- **6 `Unrated` Rows (default off, operator-visible, explicit exception metadata):**
  - `UB`: `INT-35-UB` (Fourthwall), `INT-36-UB` (Transistor).
  - `NF`: `INT-34-NF` (Micro.blog).
  - `BP`: `INT-33-BP` (Pixelfed), `INT-34-BP` (Micro.blog), `INT-36-BP` (Transistor).

## 3. Catalog & Runtime Discrepancies Reconciled

1. **`ES` Registry vs `integrationStandard.ts`:** `integration-registry.json` omits `facebook`, `linkedin`, and `bunny`; omits `announcement_import` on `deviantart`; omits `announcement_import` and `reconcile` on `tumblr`; omits `announcement_import`, `remote_update`, `remote_delete`, and `reconcile` on `discord`; marks `vimeo`, `ghost`, `flickr`, `smugmug`, `patreon`, and `soundcloud` as `api_only` instead of `studio` (and `soundcloud` `available` instead of `configuration_required`).
2. **`ES` Entry-Point Split:** `hostedApplication.ts` (`handler.ts`) omits `announcementImportService`, `directMessaging`, `organizationService`, `redditService`, and `professionalService`; `reddit`, `facebook`, and `linkedin` are mounted in `dev.ts` only.
3. **WordPress (`INT-02`):** `api_only` across `Commercial` and `ES`; Studio selector & conflict UI required in R1+.
4. **SmugMug (`INT-08`):** `Commercial` and `ES` already expose outbound `publish` and `metadata-sync`; `NF` also exposes 12 local SQLite SmugMug routes alongside 14 local Flickr routes and 6 local WhatsApp routes.
5. **YouTube (`INT-09`):** Acceptance CSV specifies `Managed` hosted project pending review, while `Commercial` and `ES` expose creator-supplied credential routes (`/studio/integrations/youtube/credentials`).
6. **LinkedIn (`INT-30`):** `Commercial` currently supports member-only publishing (`member_only_org_unavailable`); `BP` requires `linkedinOrganizationPublishing: true` with Community Management scopes and role refresh, while `NF` enforces `linkedinOrganizationPublishing: false`.
7. **Tumblr (`INT-03`) & TikTok (`INT-31`):** Tumblr enforces creator-owned consumer keys (managed writes excluded); TikTok allows inbox upload yielding `handed_off` only (Direct Post excluded).

## 4. Extra Retained Providers (7) & Roadmap Providers (29)

- **7 Extra Retained Providers (outside the 36-provider target matrix, preserved across applicable host manifests):** `bunny` (`Commercial`/`ES`/`NF`/`BP`; `applicable_to_product: false` in `UB`), `fanvue` (roadmap rank 59; `applicable_to_product: false` in `UB`), `reddit` (roadmap rank 58), `whatsapp` (roadmap rank 39), `paypal`, `website-hosting`, `ubeeq-compatible`.
- **29 `Potential` Providers (ranks 37–65 in `integration-research/roadmap.csv`):** Explicitly retained in `potential_roadmap_providers` with `target_scope: "potential_29"` and `promoted_to_target: false`.
