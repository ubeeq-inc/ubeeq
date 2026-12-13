export const CAPABILITY_MANIFEST_SCHEMA_VERSION = 1 as const;

export const PRODUCT_CODES = ["UB", "ES", "NF", "BP"] as const;
export type ProductCode = (typeof PRODUCT_CODES)[number];

export const PRIORITY_TIERS = ["P1", "P2", "P3", "P4"] as const;
export type PriorityTier = (typeof PRIORITY_TIERS)[number];

export const FIT_RATINGS = ["High", "Useful", "Low", "Unrated"] as const;
export type FitRating = (typeof FIT_RATINGS)[number];

export const OUTCOME_STATUSES = [
  "Unassessed",
  "In progress",
  "Fixture pass",
  "Dev pass",
  "Live verified",
  "Blocked",
  "Excluded"
] as const;
export type OutcomeStatus = (typeof OUTCOME_STATUSES)[number];

export const QUALIFIED_OUTCOME_STATUSES: readonly OutcomeStatus[] = [
  "Fixture pass",
  "Dev pass",
  "Live verified"
];

export const EXCEPTION_REASON_CATEGORIES = [
  "product_exclusion",
  "provider_limitation",
  "pending_approval",
  "unfinished_engineering"
] as const;
export type ExceptionReasonCategory = (typeof EXCEPTION_REASON_CATEGORIES)[number];

export const TARGET_PROVIDER_IDS: readonly string[] = Array.from(
  { length: 36 },
  (_, index) => `INT-${String(index + 1).padStart(2, "0")}`
);

export const TARGET_PROVIDER_PLATFORMS: Readonly<Record<string, string>> = {
  "INT-01": "vimeo",
  "INT-02": "wordpress",
  "INT-03": "tumblr",
  "INT-04": "deviantart",
  "INT-05": "ghost",
  "INT-06": "discord",
  "INT-07": "flickr",
  "INT-08": "smugmug",
  "INT-09": "youtube",
  "INT-10": "bluesky",
  "INT-11": "mastodon",
  "INT-12": "google_drive",
  "INT-13": "dropbox",
  "INT-14": "notion",
  "INT-15": "webflow",
  "INT-16": "blogger",
  "INT-17": "peertube",
  "INT-18": "patreon",
  "INT-19": "telegram",
  "INT-20": "kit",
  "INT-21": "mailchimp",
  "INT-22": "onedrive",
  "INT-23": "shopify",
  "INT-24": "box",
  "INT-25": "soundcloud",
  "INT-26": "pinterest",
  "INT-27": "instagram",
  "INT-28": "facebook_pages",
  "INT-29": "threads",
  "INT-30": "linkedin",
  "INT-31": "tiktok",
  "INT-32": "slack",
  "INT-33": "pixelfed",
  "INT-34": "micro_blog",
  "INT-35": "fourthwall",
  "INT-36": "transistor"
};

export const POTENTIAL_ROADMAP_BUCKETS = ["Reserve", "Specialist", "Revisit"] as const;
export type PotentialRoadmapBucket = (typeof POTENTIAL_ROADMAP_BUCKETS)[number];

export const POTENTIAL_ROADMAP_PLATFORMS: readonly string[] = [
  "Google Photos",
  "beehiiv",
  "WhatsApp Business",
  "Mixcloud",
  "X / Twitter",
  "Dailymotion",
  "Piwigo",
  "Buttondown",
  "Audius",
  "itch.io",
  "Printful",
  "Buzzsprout",
  "Sketchfab",
  "Auphonic",
  "Lulu Print API",
  "Weasyl",
  "Freesound",
  "Gumroad",
  "Ko-fi",
  "Twitch",
  "Dribbble",
  "Reddit",
  "Fanvue",
  "Spotify",
  "Substack",
  "Bandcamp",
  "Behance",
  "ArtStation",
  "Medium"
];

const normalizePlatformKey = (value: string): string =>
  value.toLowerCase().replace(/[^a-z0-9]+/g, "");

const POTENTIAL_PLATFORM_KEY_SET = new Set(
  POTENTIAL_ROADMAP_PLATFORMS.map((platform) => normalizePlatformKey(platform))
);

export const EXTRA_RETAINED_PROVIDER_IDS = [
  "bunny",
  "fanvue",
  "reddit",
  "whatsapp",
  "paypal",
  "website-hosting",
  "ubeeq-compatible"
] as const;
export type ExtraRetainedProviderId = (typeof EXTRA_RETAINED_PROVIDER_IDS)[number];

export const POTENTIAL_ROADMAP_RANKS: readonly number[] = Array.from(
  { length: 29 },
  (_, index) => index + 37
);

export interface CapabilityExceptionRecord {
  exception_id?: string;
  reason_category: ExceptionReasonCategory;
  owner: string;
  evidence: string;
  revisit_condition: string;
  affected_operation: string;
  operator_visible: true;
  customer_enabled: false;
  preserves_legacy_operation?: boolean;
}

export interface CapabilityOperationDescriptor {
  operation_name: string;
  enabled: boolean;
  customer_enabled: boolean;
  operator_visible: boolean;
  status: OutcomeStatus;
  qualification_evidence?: string;
  preserved_existing_behavior?: boolean;
  registration_modes?: readonly string[];
  policy_gates?: readonly string[];
  exception?: CapabilityExceptionRecord;
}

export interface ProviderCapabilityEntry {
  provider_id: string;
  platform: string;
  priority: PriorityTier;
  fit: FitRating;
  surface: "studio" | "api_only" | "internal" | "planned" | "excluded" | "disabled";
  registration_modes: readonly string[];
  own_app_policy: string;
  policy_restricted?: boolean;
  legacy_capabilities?: readonly string[];
  discrepancy_notes?: readonly string[];
  exception?: CapabilityExceptionRecord;
  operations: Readonly<Record<string, CapabilityOperationDescriptor>>;
}

export interface ExtraRetainedProviderEntry {
  provider_id: ExtraRetainedProviderId;
  target_scope: "extra_retained";
  applicable_to_product: boolean;
  roadmap_rank: number | null;
  surface: string;
  preserved_operations: readonly string[];
  notes: string;
}

export interface PotentialRoadmapProviderEntry {
  rank: number;
  platform: string;
  bucket: "Reserve" | "Specialist" | "Revisit";
  target_scope: "potential_29";
  promoted_to_target: false;
}

export interface ManifestPolicyGates {
  policy_id: string;
  registration_mode: "open" | "invite_only" | "organization_first" | "operator_configured";
  discovery: boolean;
  challenges: boolean;
  organizations: boolean;
  organization_approval_gate_default: boolean;
  linkedin_organization_publishing: boolean;
  adult_assurance_required?: boolean;
  settlement_mode?: "unmetered_self_hosted" | "provider" | "manual_settlement";
}

export interface IntegrationCapabilityManifest {
  schema_version: typeof CAPABILITY_MANIFEST_SCHEMA_VERSION;
  manifest_id: string;
  product_code: ProductCode;
  deployment_kind: "self_hosted" | "reference" | "hosted_commercial" | "hosted_product" | "local_sqlite";
  reviewed_at: string;
  reviewed_by: string;
  defaultNewOperationState: "off";
  billing_independent?: boolean;
  policy_gates: ManifestPolicyGates;
  providers: Readonly<Record<string, ProviderCapabilityEntry>>;
  extra_retained_providers: readonly ExtraRetainedProviderEntry[];
  potential_roadmap_providers: readonly PotentialRoadmapProviderEntry[];
}

const isNonEmptyString = (value: unknown): value is string =>
  typeof value === "string" && value.trim().length > 0;

export const validateCapabilityExceptionRecord = (
  exception: CapabilityExceptionRecord,
  contextLabel: string
): void => {
  if (!exception || typeof exception !== "object") {
    throw new Error(`${contextLabel}: exception metadata is required.`);
  }
  if (!EXCEPTION_REASON_CATEGORIES.includes(exception.reason_category)) {
    throw new Error(
      `${contextLabel}: invalid reason_category "${String(exception.reason_category)}".`
    );
  }
  if (!isNonEmptyString(exception.owner)) {
    throw new Error(`${contextLabel}: exception.owner must be a non-empty string.`);
  }
  if (!isNonEmptyString(exception.evidence)) {
    throw new Error(`${contextLabel}: exception.evidence must be a non-empty string.`);
  }
  if (!isNonEmptyString(exception.revisit_condition)) {
    throw new Error(`${contextLabel}: exception.revisit_condition must be a non-empty string.`);
  }
  if (!isNonEmptyString(exception.affected_operation)) {
    throw new Error(`${contextLabel}: exception.affected_operation must be a non-empty string.`);
  }
  if (exception.operator_visible !== true) {
    throw new Error(`${contextLabel}: exception.operator_visible must be true.`);
  }
  if (exception.customer_enabled !== false) {
    throw new Error(`${contextLabel}: exception.customer_enabled must be false.`);
  }
};

export const validateIntegrationCapabilityManifest = (
  manifest: IntegrationCapabilityManifest
): IntegrationCapabilityManifest => {
  if (!manifest || typeof manifest !== "object") {
    throw new Error("Capability manifest must be an object.");
  }
  if (manifest.schema_version !== CAPABILITY_MANIFEST_SCHEMA_VERSION) {
    throw new Error(`Unsupported capability manifest schema_version: ${String(manifest.schema_version)}`);
  }
  if (!isNonEmptyString(manifest.manifest_id)) {
    throw new Error("manifest_id must be a non-empty string.");
  }
  if (!PRODUCT_CODES.includes(manifest.product_code)) {
    throw new Error(`Unsupported product_code: ${String(manifest.product_code)}`);
  }
  if (manifest.defaultNewOperationState !== "off") {
    throw new Error(`defaultNewOperationState must be "off", got "${String(manifest.defaultNewOperationState)}".`);
  }
  if (!isNonEmptyString(manifest.reviewed_at) || !isNonEmptyString(manifest.reviewed_by)) {
    throw new Error("reviewed_at and reviewed_by must be non-empty strings.");
  }
  if (manifest.product_code === "UB" && manifest.deployment_kind === "self_hosted" && manifest.billing_independent !== true) {
    throw new Error("Self-hosted UB manifest must set billing_independent: true.");
  }
  if (!manifest.policy_gates || typeof manifest.policy_gates !== "object") {
    throw new Error("policy_gates is required.");
  }
  if (manifest.product_code === "NF") {
    if (manifest.policy_gates.discovery !== false || manifest.policy_gates.challenges !== false) {
      throw new Error("NF capability manifest must enforce discovery: false and challenges: false.");
    }
    if (manifest.policy_gates.organizations !== false || manifest.policy_gates.linkedin_organization_publishing !== false) {
      throw new Error("NF capability manifest must enforce organizations: false and linkedin_organization_publishing: false.");
    }
  }
  if (manifest.product_code === "BP") {
    if (manifest.policy_gates.discovery !== false || manifest.policy_gates.challenges !== false) {
      throw new Error("BP capability manifest must enforce discovery: false and challenges: false.");
    }
    if (manifest.policy_gates.organizations !== true || manifest.policy_gates.organization_approval_gate_default !== true) {
      throw new Error("BP capability manifest must enforce organizations: true and organization_approval_gate_default: true.");
    }
  }

  // Validate all 36 target providers are present and unique.
  const providerEntries = Object.entries(manifest.providers ?? {});
  const seenTargetIds = new Set<string>();
  for (const [key, provider] of providerEntries) {
    const label = `${manifest.manifest_id}:${key}`;
    if (!TARGET_PROVIDER_IDS.includes(provider.provider_id)) {
      throw new Error(`${label}: unexpected target provider_id "${provider.provider_id}".`);
    }
    if (seenTargetIds.has(provider.provider_id)) {
      throw new Error(`${label}: duplicate target provider_id "${provider.provider_id}".`);
    }
    seenTargetIds.add(provider.provider_id);

    if (!isNonEmptyString(provider.platform)) {
      throw new Error(`${label}: provider.platform must be a non-empty string.`);
    }
    if (POTENTIAL_PLATFORM_KEY_SET.has(normalizePlatformKey(provider.platform))) {
      throw new Error(
        `${label}: cannot slot Potential roadmap platform "${provider.platform}" under target provider "${provider.provider_id}".`
      );
    }
    const expectedPlatform = TARGET_PROVIDER_PLATFORMS[provider.provider_id];
    if (provider.platform !== expectedPlatform) {
      throw new Error(
        `${label}: provider.platform "${provider.platform}" does not match canonical target "${expectedPlatform}" for "${provider.provider_id}".`
      );
    }

    if (!FIT_RATINGS.includes(provider.fit)) {
      throw new Error(`${label}: invalid fit "${String(provider.fit)}".`);
    }
    if (!PRIORITY_TIERS.includes(provider.priority)) {
      throw new Error(`${label}: invalid priority "${String(provider.priority)}".`);
    }
    if (!Array.isArray(provider.registration_modes) || provider.registration_modes.length === 0) {
      throw new Error(`${label}: registration_modes must be a non-empty array.`);
    }

    const opEntries = Object.entries(provider.operations ?? {});
    if (opEntries.length === 0) {
      throw new Error(`${label}: provider must declare at least one operation.`);
    }

    const providerIsRestricted =
      provider.fit === "Low" ||
      provider.fit === "Unrated" ||
      provider.policy_restricted === true ||
      ["Hold", "Review", "Required", "Pilot app", "Pilot both", "Bot review", "Instance", "Site access", "App token", "Customer key"].includes(
        provider.own_app_policy
      );

    if (provider.exception !== undefined) {
      validateCapabilityExceptionRecord(provider.exception, `${label}.exception`);
    }

    for (const [opKey, op] of opEntries) {
      const opLabel = `${label}.${opKey}`;
      if (!OUTCOME_STATUSES.includes(op.status)) {
        throw new Error(`${opLabel}: invalid status "${String(op.status)}".`);
      }
      if (op.operator_visible !== true) {
        throw new Error(`${opLabel}: operator_visible must be true for all declared and blocked operations.`);
      }

      const qualified = QUALIFIED_OUTCOME_STATUSES.includes(op.status);
      if (op.customer_enabled === true || op.enabled === true) {
        if (!qualified || !isNonEmptyString(op.qualification_evidence)) {
          throw new Error(
            `${opLabel}: operation cannot have enabled/customer_enabled=true without qualified status and non-empty qualification_evidence.`
          );
        }
        if (op.status === "Blocked" || op.status === "Excluded") {
          throw new Error(`${opLabel}: blocked or excluded operation cannot be enabled for customers.`);
        }
      }

      const opNeedsException =
        op.status === "Blocked" ||
        op.status === "Excluded" ||
        provider.fit === "Low" ||
        provider.fit === "Unrated";

      if (opNeedsException) {
        const exc = op.exception ?? provider.exception;
        if (!exc) {
          throw new Error(`${opLabel}: missing required exception metadata for ${provider.fit}/${op.status} capability.`);
        }
        validateCapabilityExceptionRecord(exc, opLabel);
      } else if (providerIsRestricted && !op.exception && !provider.exception) {
        throw new Error(`${opLabel}: policy-restricted provider (${provider.own_app_policy}) requires exception metadata.`);
      }
    }
  }

  for (const targetId of TARGET_PROVIDER_IDS) {
    if (!seenTargetIds.has(targetId)) {
      throw new Error(`${manifest.manifest_id}: missing target provider ${targetId}.`);
    }
  }

  // Validate all 29 Potential roadmap providers (ranks 37..65) are explicitly retained and NOT promoted.
  const roadmap = manifest.potential_roadmap_providers ?? [];
  if (roadmap.length !== 29) {
    throw new Error(`${manifest.manifest_id}: expected 29 potential_roadmap_providers, got ${roadmap.length}.`);
  }
  const seenRanks = new Set<number>();
  for (const item of roadmap) {
    if (!POTENTIAL_ROADMAP_RANKS.includes(item.rank) || seenRanks.has(item.rank)) {
      throw new Error(`${manifest.manifest_id}: invalid or duplicate roadmap rank ${String(item.rank)}.`);
    }
    seenRanks.add(item.rank);
    if (item.target_scope !== "potential_29" || item.promoted_to_target !== false) {
      throw new Error(`${manifest.manifest_id}: roadmap rank ${item.rank} (${item.platform}) must remain target_scope="potential_29" and promoted_to_target=false.`);
    }
    if (!isNonEmptyString(item.platform)) {
      throw new Error(`${manifest.manifest_id}: roadmap rank ${item.rank} missing platform.`);
    }
    if (!POTENTIAL_ROADMAP_BUCKETS.includes(item.bucket)) {
      throw new Error(`${manifest.manifest_id}: roadmap rank ${item.rank} invalid bucket "${String(item.bucket)}".`);
    }
  }

  // Validate all 7 extra retained providers are accounted for.
  const extraRetained = manifest.extra_retained_providers ?? [];
  const seenExtra = new Set<string>();
  for (const entry of extraRetained) {
    if (!EXTRA_RETAINED_PROVIDER_IDS.includes(entry.provider_id) || seenExtra.has(entry.provider_id)) {
      throw new Error(`${manifest.manifest_id}: invalid or duplicate extra_retained provider "${String(entry.provider_id)}".`);
    }
    seenExtra.add(entry.provider_id);
    if (entry.target_scope !== "extra_retained" || typeof entry.applicable_to_product !== "boolean" || !isNonEmptyString(entry.notes)) {
      throw new Error(`${manifest.manifest_id}: extra_retained provider "${entry.provider_id}" missing required accountability fields.`);
    }
  }
  for (const id of EXTRA_RETAINED_PROVIDER_IDS) {
    if (!seenExtra.has(id)) {
      throw new Error(`${manifest.manifest_id}: missing extra_retained provider "${id}".`);
    }
  }

  return manifest;
};

export const LOGICAL_PERSISTENCE_RECORDS = [
  "registration_authorization_binding",
  "inventory_source_mapping",
  "intent_and_approval",
  "attempt_outbox_lease",
  "receipt_and_event_inbox",
  "membership_projection"
] as const;
export type LogicalPersistenceRecord = (typeof LOGICAL_PERSISTENCE_RECORDS)[number];

export const LIFECYCLE_STAGES = [
  "provider_discovery",
  "application_admin",
  "connection_setup",
  "destination_discovery",
  "inventory_snapshot",
  "import_items",
  "preview",
  "approval",
  "execute_operation",
  "job_control",
  "receipt_and_activity",
  "webhook_ingress",
  "disconnect_cleanup"
] as const;
export type LifecycleStage = (typeof LIFECYCLE_STAGES)[number];

export interface ExpandedOperationAuthority {
  registration_mode: string;
  plan_or_role: {
    actor_roles: readonly string[];
    requires_paid_plan_for_own_app: boolean;
    tenant_and_cell_scoped: true;
  };
  consent_scope: {
    required_scopes: readonly string[];
    single_use_consent_binding: boolean;
    execution_time_recheck: boolean;
  };
  bp_org_approval: boolean;
  nf_adult_assurance: boolean;
  discovery: false;
  challenges: false;
}

export interface PuddleFixtureReference {
  works: readonly string[];
  matrix_cases: readonly string[];
  product_map_code: ProductCode;
  issue_ref: "rain/issue.json";
  creator_ref: "profile/creator.json";
}

export interface ExpandedOperationCase {
  row_id: string;
  provider_id: string;
  product: ProductCode;
  priority: PriorityTier;
  fit: FitRating;
  operation_id: string;
  lifecycle_stage: LifecycleStage;
  operation_name: string;
  legacy_capability_mapped: string | null;
  http_method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "WORKER";
  path: string;
  legacy_paths: readonly string[];
  input_fixture: string;
  output_fixture: string;
  required_authority: ExpandedOperationAuthority;
  transport: string;
  side_effect: string;
  persistence_keys: readonly string[];
  current_rust_status: "none" | "partial_crate" | "partial_lambda" | "host_gate_only" | "parity_verified";
  existing_rust_refs: readonly string[];
  missing_behavior: readonly string[];
  puddle_fixture_ref: PuddleFixtureReference;
  outcome_status: OutcomeStatus;
  default_enabled: false;
  operator_visible: true;
  customer_enabled: false;
  exception?: CapabilityExceptionRecord;
}

export interface AcceptanceRowExpansion {
  row_id: string;
  provider_id: string;
  provider_slug: string;
  platform_label: string;
  product: ProductCode;
  priority: PriorityTier;
  fit: FitRating;
  delivery_expectation: string;
  registration: string;
  own_app: string;
  baseline: string;
  legacy_capabilities: readonly string[];
  catalog_discrepancies: readonly string[];
  outcome_status: OutcomeStatus;
  default_enabled: false;
  operator_visible: true;
  customer_enabled: false;
  exception: CapabilityExceptionRecord;
  operations: readonly ExpandedOperationCase[];
}

export interface OperationExpansion144Document {
  schema_version: typeof CAPABILITY_MANIFEST_SCHEMA_VERSION;
  milestone: "M1b";
  source_csv: string;
  roadmap_csv: string;
  puddle_matrix_csv: string;
  total_rows: 144;
  providers_count: 36;
  products: readonly ProductCode[];
  logical_persistence_records: readonly LogicalPersistenceRecord[];
  legacy_persistence_tables: readonly string[];
  rows: readonly AcceptanceRowExpansion[];
  p4_cross_provider_scenario: {
    scenario_id: "P4-SCENARIO-FOURTHWALL-TRANSISTOR";
    prerequisites: readonly string[];
    entities: readonly string[];
    operations: readonly string[];
    invariants: readonly string[];
    puddle_fixture_ref: {
      works: readonly string[];
      matrix_cases: readonly string[];
    };
  };
  extra_retained_providers: readonly ExtraRetainedProviderEntry[];
  potential_roadmap_providers: readonly PotentialRoadmapProviderEntry[];
}

export interface OutcomeLedgerEntry {
  ledger_entry_id: string;
  row_id: string;
  provider_id: string;
  product: ProductCode;
  operation_id: string | null;
  status: OutcomeStatus;
  default_enabled: false;
  operator_visible: true;
  customer_enabled: false;
  puddle_cases: readonly string[];
  evidence: string;
  blocker: string | null;
  decision_ref: string | null;
}

export interface OutcomeLedgerDocument {
  schema_version: typeof CAPABILITY_MANIFEST_SCHEMA_VERSION;
  milestone: "M1b";
  source_csv: string;
  total_rows: 144;
  status_counts: Readonly<Record<OutcomeStatus, number>>;
  entries: readonly OutcomeLedgerEntry[];
}

export const validateOperationExpansion144 = (
  doc: OperationExpansion144Document
): OperationExpansion144Document => {
  if (doc.schema_version !== CAPABILITY_MANIFEST_SCHEMA_VERSION) {
    throw new Error(`Unsupported operation expansion schema_version: ${String(doc.schema_version)}`);
  }
  if (doc.total_rows !== 144 || doc.providers_count !== 36 || doc.rows.length !== 144) {
    throw new Error(`Expected 144 rows across 36 providers, got ${doc.rows?.length}.`);
  }
  for (const logicalRecord of LOGICAL_PERSISTENCE_RECORDS) {
    if (!doc.logical_persistence_records.includes(logicalRecord)) {
      throw new Error(`Missing logical persistence record ${logicalRecord}.`);
    }
  }

  const seenRowIds = new Set<string>();
  const expectedRowIds = new Set<string>();
  for (const targetId of TARGET_PROVIDER_IDS) {
    for (const product of PRODUCT_CODES) {
      expectedRowIds.add(`${targetId}-${product}`);
    }
  }

  for (const row of doc.rows) {
    if (!expectedRowIds.has(row.row_id) || seenRowIds.has(row.row_id)) {
      throw new Error(`Invalid or duplicate row_id "${row.row_id}".`);
    }
    seenRowIds.add(row.row_id);
    if (row.default_enabled !== false || row.customer_enabled !== false || row.operator_visible !== true) {
      throw new Error(`${row.row_id}: must default off (default_enabled=false, customer_enabled=false, operator_visible=true).`);
    }
    if (!OUTCOME_STATUSES.includes(row.outcome_status)) {
      throw new Error(`${row.row_id}: invalid outcome_status "${String(row.outcome_status)}".`);
    }
    validateCapabilityExceptionRecord(row.exception, `${row.row_id}.exception`);

    if (!Array.isArray(row.operations) || row.operations.length === 0) {
      throw new Error(`${row.row_id}: operations must be non-empty.`);
    }
    const stagesPresent = new Set<string>();
    for (const op of row.operations) {
      if (op.row_id !== row.row_id || op.provider_id !== row.provider_id || op.product !== row.product || op.priority !== row.priority || op.fit !== row.fit) {
        throw new Error(`${op.operation_id}: row metadata mismatch.`);
      }
      if (!isNonEmptyString(op.operation_name) || !isNonEmptyString(op.http_method) || !isNonEmptyString(op.path)) {
        throw new Error(`${op.operation_id}: missing operation_name, http_method, or path.`);
      }
      if (!Array.isArray(op.legacy_paths)) {
        throw new Error(`${op.operation_id}: legacy_paths must be an array.`);
      }
      if (!isNonEmptyString(op.input_fixture) || !isNonEmptyString(op.output_fixture)) {
        throw new Error(`${op.operation_id}: missing input_fixture or output_fixture.`);
      }
      if (!op.required_authority || op.required_authority.discovery !== false || op.required_authority.challenges !== false) {
        throw new Error(`${op.operation_id}: required_authority must enforce discovery=false and challenges=false.`);
      }
      if (row.product === "BP" && ["preview", "approval", "execute_operation"].includes(op.lifecycle_stage) && op.required_authority.bp_org_approval !== true) {
        throw new Error(`${op.operation_id}: BP ${op.lifecycle_stage} must require bp_org_approval=true.`);
      }
      if (row.product === "NF" && ["import_items", "preview", "execute_operation"].includes(op.lifecycle_stage) && op.required_authority.nf_adult_assurance !== true) {
        throw new Error(`${op.operation_id}: NF ${op.lifecycle_stage} must require nf_adult_assurance=true.`);
      }
      if (!isNonEmptyString(op.transport) || !isNonEmptyString(op.side_effect)) {
        throw new Error(`${op.operation_id}: missing transport or side_effect.`);
      }
      if (!Array.isArray(op.persistence_keys) || op.persistence_keys.length === 0) {
        throw new Error(`${op.operation_id}: persistence_keys must be non-empty.`);
      }
      if (!Array.isArray(op.existing_rust_refs) || op.existing_rust_refs.some((ref: unknown) => !isNonEmptyString(ref))) {
        throw new Error(`${op.operation_id}: existing_rust_refs must be an array of non-empty strings.`);
      }
      if (op.current_rust_status === "none" && op.existing_rust_refs.length !== 0) {
        throw new Error(`${op.operation_id}: existing_rust_refs must be empty when current_rust_status is "none".`);
      }
      if (op.current_rust_status !== "none" && op.existing_rust_refs.length === 0) {
        throw new Error(`${op.operation_id}: existing_rust_refs must be non-empty when current_rust_status is "${op.current_rust_status}".`);
      }
      if (row.product === "UB") {
        for (const legacyPath of op.legacy_paths) {
          if (
            legacyPath.includes("/vimeo/publications") ||
            legacyPath.includes("/wordpress/publications") ||
            legacyPath.includes("/studio/integrations/")
          ) {
            throw new Error(`${op.operation_id}: UB row cannot claim non-UB legacy_path "${legacyPath}".`);
          }
        }
      }
      if (!Array.isArray(op.missing_behavior) || op.missing_behavior.length === 0) {
        throw new Error(`${op.operation_id}: missing_behavior must be non-empty.`);
      }
      if (!op.puddle_fixture_ref || !Array.isArray(op.puddle_fixture_ref.works) || op.puddle_fixture_ref.works.length === 0 || !Array.isArray(op.puddle_fixture_ref.matrix_cases) || op.puddle_fixture_ref.matrix_cases.length === 0) {
        throw new Error(`${op.operation_id}: puddle_fixture_ref must reference works and matrix_cases.`);
      }
      if (op.default_enabled !== false || op.customer_enabled !== false || op.operator_visible !== true) {
        throw new Error(`${op.operation_id}: must default off and remain operator_visible.`);
      }
      if ((op.outcome_status === "Blocked" || op.outcome_status === "Excluded") && !op.exception) {
        throw new Error(`${op.operation_id}: Blocked/Excluded operation requires exception metadata.`);
      }
      if (op.exception) {
        validateCapabilityExceptionRecord(op.exception, `${op.operation_id}.exception`);
      }
      stagesPresent.add(op.lifecycle_stage);
    }

    for (const requiredStage of [
      "provider_discovery",
      "connection_setup",
      "destination_discovery",
      "preview",
      "approval",
      "job_control",
      "receipt_and_activity",
      "disconnect_cleanup"
    ]) {
      if (!stagesPresent.has(requiredStage)) {
        throw new Error(`${row.row_id}: missing required lifecycle stage ${requiredStage}.`);
      }
    }
    if (!stagesPresent.has("execute_operation") && !stagesPresent.has("import_items")) {
      throw new Error(`${row.row_id}: must declare execute_operation or import_items.`);
    }
  }

  if (doc.p4_cross_provider_scenario?.scenario_id !== "P4-SCENARIO-FOURTHWALL-TRANSISTOR") {
    throw new Error("Missing P4-SCENARIO-FOURTHWALL-TRANSISTOR scenario.");
  }
  if (!Array.isArray(doc.potential_roadmap_providers) || doc.potential_roadmap_providers.length !== 29) {
    throw new Error("Expected all 29 potential_roadmap_providers.");
  }
  const seenRoadmapRanks = new Set<number>();
  for (const item of doc.potential_roadmap_providers) {
    if (!POTENTIAL_ROADMAP_RANKS.includes(item.rank) || seenRoadmapRanks.has(item.rank)) {
      throw new Error(`Invalid or duplicate roadmap rank ${String(item.rank)} in operation expansion.`);
    }
    seenRoadmapRanks.add(item.rank);
    if (item.target_scope !== "potential_29" || item.promoted_to_target !== false) {
      throw new Error(
        `Roadmap rank ${item.rank} (${item.platform}) must remain target_scope="potential_29" and promoted_to_target=false.`
      );
    }
    if (!isNonEmptyString(item.platform)) {
      throw new Error(`Roadmap rank ${item.rank} missing platform.`);
    }
    if (!POTENTIAL_ROADMAP_BUCKETS.includes(item.bucket)) {
      throw new Error(`Roadmap rank ${item.rank} invalid bucket "${String(item.bucket)}".`);
    }
  }
  for (const rank of POTENTIAL_ROADMAP_RANKS) {
    if (!seenRoadmapRanks.has(rank)) {
      throw new Error(`Missing contiguous roadmap rank ${rank} in operation expansion.`);
    }
  }
  if (!Array.isArray(doc.extra_retained_providers) || doc.extra_retained_providers.length !== 7) {
    throw new Error("Expected all 7 extra_retained_providers.");
  }

  return doc;
};

export const validateOutcomeLedger = (
  ledger: OutcomeLedgerDocument
): OutcomeLedgerDocument => {
  if (ledger.schema_version !== CAPABILITY_MANIFEST_SCHEMA_VERSION) {
    throw new Error(`Unsupported outcome ledger schema_version: ${String(ledger.schema_version)}`);
  }
  if (ledger.total_rows !== 144) {
    throw new Error(`Expected total_rows=144, got ${String(ledger.total_rows)}`);
  }
  const rowEntries = ledger.entries.filter((entry) => entry.operation_id === null);
  if (rowEntries.length !== 144) {
    throw new Error(`Expected 144 row-level rollup entries in outcome ledger, got ${rowEntries.length}.`);
  }

  const expectedRowIds = new Set<string>();
  for (const targetId of TARGET_PROVIDER_IDS) {
    for (const product of PRODUCT_CODES) {
      expectedRowIds.add(`${targetId}-${product}`);
    }
  }
  const seenRowIds = new Set<string>();
  const talliedCounts: Record<OutcomeStatus, number> = {
    "Unassessed": 0,
    "In progress": 0,
    "Fixture pass": 0,
    "Dev pass": 0,
    "Live verified": 0,
    "Blocked": 0,
    "Excluded": 0
  };
  for (const rowEntry of rowEntries) {
    if (!expectedRowIds.has(rowEntry.row_id) || seenRowIds.has(rowEntry.row_id)) {
      throw new Error(`Invalid or duplicate row_id "${rowEntry.row_id}" in outcome ledger rollups.`);
    }
    seenRowIds.add(rowEntry.row_id);
    if (!OUTCOME_STATUSES.includes(rowEntry.status)) {
      throw new Error(`${rowEntry.ledger_entry_id}: invalid status "${String(rowEntry.status)}".`);
    }
    talliedCounts[rowEntry.status] += 1;
  }
  for (const expectedId of expectedRowIds) {
    if (!seenRowIds.has(expectedId)) {
      throw new Error(`Missing row_id "${expectedId}" in outcome ledger rollups.`);
    }
  }
  if (!ledger.status_counts || typeof ledger.status_counts !== "object") {
    throw new Error("Outcome ledger status_counts is required.");
  }
  for (const status of OUTCOME_STATUSES) {
    if (ledger.status_counts[status] !== talliedCounts[status]) {
      throw new Error(
        `Outcome ledger status_counts["${status}"]=${String(ledger.status_counts[status])} does not match tallied row-level count ${talliedCounts[status]}.`
      );
    }
  }

  for (const entry of ledger.entries) {
    if (!OUTCOME_STATUSES.includes(entry.status)) {
      throw new Error(`${entry.ledger_entry_id}: invalid status "${String(entry.status)}".`);
    }
    if (entry.default_enabled !== false || entry.customer_enabled !== false || entry.operator_visible !== true) {
      throw new Error(`${entry.ledger_entry_id}: must default off and remain operator_visible.`);
    }
    if (entry.status === "Blocked" && !isNonEmptyString(entry.blocker)) {
      throw new Error(`${entry.ledger_entry_id}: Blocked entry requires a non-empty blocker.`);
    }
    if (entry.status === "Excluded" && !isNonEmptyString(entry.decision_ref)) {
      throw new Error(`${entry.ledger_entry_id}: Excluded entry requires a non-empty decision_ref.`);
    }
  }
  return ledger;
};
