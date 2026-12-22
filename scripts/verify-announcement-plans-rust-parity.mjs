// Differential checks against the public TypeScript domain functions.
// All dates, destinations, identifiers and evidence are synthetic.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  createAnnouncementPlan,
  announcementDestinationKey,
  defaultCollectionAnnouncementPreferences,
  resolveCollectionAnnouncementPreferences,
  validateCollectionAnnouncementPreferences,
  validateAnnouncementLatePolicy,
  validateAnnouncementTiming,
  resolveAnnouncementCivilTime,
  evaluateAnnouncementPlan,
  announcementLogicalRow,
  reserveAnnouncementMaterialization,
  completeAnnouncementMaterialization,
  assertAnnouncementSendEligible,
  replaceUnsentAnnouncementSteps,
  aggregateAnnouncementSteps,
} from "@ubeeq/core";

const cases = [];
const now = "2026-06-03T17:00:00.750Z";
const fields = {
  tenantId: "space",
  creatorId: "author",
  planId: "plan",
  actorId: "owner",
  now,
  kind: "ad_hoc",
  origin: "manual",
  behaviour: "automatic",
  latePolicy: { mode: "hold", maximumLatenessMs: 750 },
  authorizationRevision: 1,
};
const plan = createAnnouncementPlan(fields);
const reserved = reserveAnnouncementMaterialization(plan, 1, now);
const materialized = completeAnnouncementMaterialization(
  reserved,
  2,
  "announcement:plan",
  now,
);
const add = (operation, data) => cases.push({ operation, ...data });
const step = (logicalStepId, state = "pending") => ({
  logicalStepId,
  state,
  destinationKey: "target-" + logicalStepId,
  generation: 1,
  deliveryId: "delivery-" + logicalStepId,
  contentRevision: "original",
  dueAt: now,
});
const replacement = (logicalStepId) => ({
  logicalStepId,
  deliveryId: "replacement-" + logicalStepId,
  contentRevision: "second",
  dueAt: now,
});
const hold = {
  code: "SOURCE_CHANGED",
  requiresReview: true,
  message: "Check source.",
};
const holdStates = [
  "waiting_publication",
  "waiting_parent",
  "ready_to_prepare",
  "active",
  "held",
  "cancelled",
  "completed",
];
const states = [
  "pending",
  "sending",
  "published",
  "provider_draft",
  "failed",
  "needs_reconciliation",
  "cancelled",
];
for (const extra of [
  {},
  { origin: "imported" },
  { authorizationRevision: 0 },
  { authorizationRevision: 1.5 },
  { kind: "other" },
  { behaviour: "other" },
  { kind: "follow_up" },
  { kind: "follow_up", parentPlanId: "parent" },
  { origin: "collection_automation" },
  { releaseId: "release" },
  ...["", "space ", "\u007f", "\u0001", "🫧".repeat(500), "🫧".repeat(501)].map(
    (creatorId) => ({ creatorId }),
  ),
  ...[null, 0, 50, -1, 1.5, undefined].map((maximumLatenessMs) => ({
    latePolicy: { mode: "send_when_ready", maximumLatenessMs },
  })),
  ...[
    "2026-06-03T17:00:00",
    "2026-06-03T17:00:00.0005Z",
    "2026-06-03T17:00:00+04:30",
    "2026-02-29T17:00:00Z",
    "2026-02-30T17:00:00Z",
    "2026-06-03T24:00:00.000Z",
    "2026-06-03T24:00:00.001Z",
    "2026-06-03T17:00:60Z",
    "2026-06-03T17:00:00.999+24:00",
  ].map((now) => ({ now })),
])
  add("create", { fields: { ...fields, ...extra } });
for (const kind of ["initial", "additions"])
  for (const behaviour of ["draft", "automatic"]) {
    add("create", {
      fields: {
        ...fields,
        kind,
        origin: "collection_automation",
        releaseId: "release",
        collectionId: "collection",
        effectivePreferences: { settings: { [kind]: { behaviour } } },
      },
    });
  }
for (const gateState of holdStates)
  for (const behaviour of ["draft", "automatic"]) {
    const target = { ...plan, gateState, behaviour };
    for (const item of [plan, reserved, materialized])
      add("row", { plan: { ...item, gateState, behaviour } });
    for (const featureEnabled of [true, false])
      for (const expectedRevision of [1, 2]) {
        add("evaluate", {
          plan: target,
          expectedRevision,
          featureEnabled,
          now,
        });
      }
    add("reserve", { plan: target, expectedRevision: 1, now });
  }
for (const p of [
  plan,
  reserved,
  materialized,
  { ...reserved, holds: [hold] },
]) {
  for (const announcementId of ["announcement:plan", "other", ""])
    for (const expectedRevision of [p.revision, p.revision + 1]) {
      for (const op of ["reserve", "complete"])
        add(op, { plan: p, expectedRevision, now, announcementId });
    }
}
for (const reviewedAuthorizationRevision of [undefined, 1, 2, 0, 2.5])
  for (const featureEnabled of [true, false]) {
    const sticky = [
      hold,
      { ...hold, code: "RULES_CHANGED", requiresReview: false },
      { ...hold, code: "SOURCE_CHANGED", evidence: "new" },
      { ...hold, code: "LINK_NOT_READY" },
    ];
    add("evaluate", {
      plan: { ...plan, gateState: "held", holds: sticky },
      expectedRevision: 1,
      reviewedAuthorizationRevision,
      validationHolds: [hold],
      featureEnabled,
      now,
    });
  }
for (const behaviour of ["draft", "automatic"])
  for (const kind of ["initial", "follow_up"])
    for (const materialization of [undefined, materialized.materialization])
      for (const releaseReadyAt of [undefined, "2026-06-02T12:00:00Z"])
        for (const readiness of [
          undefined,
          { ready: true },
          { ready: false, holds: [hold] },
          {
            ready: false,
            holds: [{ code: "PUBLICATION_PENDING", message: "Wait" }],
          },
        ])
          for (const state of [
            undefined,
            "held",
            "waiting_parent",
            "waiting_publication",
            "cancelled",
            "scheduled",
            "due",
          ]) {
            add("evaluate", {
              plan: {
                ...plan,
                behaviour,
                releaseId: "release",
                kind,
                releaseReadyAt,
                materialization,
              },
              expectedRevision: 1,
              featureEnabled: true,
              readiness,
              schedule: state
                ? { state, holds: state === "held" ? [hold] : [] }
                : undefined,
              now,
            });
          }
const send = {
  plan: materialized,
  step: step("a"),
  featureEnabled: true,
  authorizationValid: true,
  sourceAvailable: true,
  linksAvailable: true,
  policyAllowed: true,
  expectedRevision: 3,
  expectedGeneration: 1,
  now,
};
for (const key of [
  "featureEnabled",
  "authorizationValid",
  "sourceAvailable",
  "linksAvailable",
  "policyAllowed",
])
  add("send", { ...send, [key]: false });
for (const target of [
  {},
  { holds: [hold] },
  { materialization: reserved.materialization },
  { behaviour: "draft" },
  { schedule: { state: "held" } },
  { gateState: "completed" },
  ...[null, 0, 500, 749, 750, 751].map((maximumLatenessMs) => ({
    latePolicy: { mode: "hold", maximumLatenessMs },
  })),
]) {
  for (const dueAt of [
    "2026-06-03T17:00:00Z",
    now,
    "2026-06-03T17:00:00.751Z",
    "2026-06-03T12:00:00-05:00",
  ]) {
    add("send", {
      ...send,
      plan: { ...materialized, ...target },
      step: { ...step("a"), dueAt },
    });
  }
}
for (const state of states) add("send", { ...send, step: step("a", state) });
for (const change of [
  { expectedGeneration: 2 },
  { expectedRevision: 2 },
  { step: { ...step("a"), generation: 2 } },
])
  add("send", { ...send, ...change });
const edit = {
  plan: materialized,
  expectedRevision: 3,
  expectedGeneration: 1,
  now,
  steps: [step("a"), step("b")],
  replacements: [replacement("a"), replacement("b")],
};
for (const first of states)
  for (const second of states) {
    const steps = [{ ...step("a", first), sentAt: now }, step("b", second)];
    for (const expected of [["a", "b"], ["b"], ["missing"], [], ["a", "a"]])
      add("aggregate", { expected, steps });
    for (const replacements of [[replacement("a")], edit.replacements])
      add("replace", { ...edit, steps, replacements });
  }
for (const extra of [
  { steps: [step("a"), step("a")] },
  { replacements: [] },
  { expectedGeneration: 2 },
  { expectedRevision: 1 },
  { replacements: [replacement("a"), replacement("a")] },
  { replacements: [replacement("unknown")] },
  { replacements: [{ ...replacement("a"), deliveryId: "delivery-b" }] },
  { replacements: [{ ...replacement("a"), dueAt: "missing" }] },
  {
    replacements: [
      replacement("a"),
      { ...replacement("b"), deliveryId: "replacement-a" },
    ],
  },
]) {
  add("replace", { ...edit, ...extra });
}
add("aggregate", { expected: ["a"], steps: [step("a"), step("a")] });
// Exercise stored preferences independently from collection publication.
// Never consult this machine's local time or connect to a destination.
const settings = defaultCollectionAnnouncementPreferences("UTC");
const destination = (i) => ({
  binding: {
    provider: "service",
    accountId: "account",
    connectionId: "connection",
    targetId: "group-" + i,
    postType: "article",
  },
});
const first = destination(1);
const other = destination(2);
const selected = announcementDestinationKey(first.binding);
const missing = announcementDestinationKey(other.binding);
const link = { destinationKey: selected, label: "Read" };
const active = {
  ...settings.initial,
  behaviour: "draft",
  destinations: [first],
  links: { primary: link, secondary: [] },
};
const asset = (i) => ({
  assetId: "asset-" + i,
  altText: "{{collection.title}}",
  caption: "Now",
});
const managed = (assets) => ({ mode: "managed_previews", assets });
const series = (count, item) =>
  Array.from({ length: count }, (_, i) => item(i));
const variants = [
  active,
  { ...active, behaviour: "automatic" },
  { ...active, behaviour: "invalid" },
  { ...active, destinations: [] },
  { ...active, destinations: [first, first] },
  {
    ...active,
    destinations: [first, { binding: { ...other.binding, accountId: " " } }],
  },
  { ...active, destinations: series(100, destination) },
  { ...active, destinations: series(101, destination) },
  { ...active, links: { secondary: [link] } },
  {
    ...active,
    links: { primary: { ...link, label: " label" }, secondary: [] },
  },
  {
    ...active,
    links: { primary: link, secondary: [{ ...link, destinationKey: "" }] },
  },
  ...[
    { mode: "all_required" },
    { mode: "some" },
    { mode: "primary_destination", destinationKey: selected },
    { mode: "primary_destination", destinationKey: "" },
  ].map((completion) => ({ ...active, completion })),
  ...[
    { mode: "cover", altText: "Preview", caption: "{{release.label}}" },
    { mode: "cover", altText: "{{" },
    { mode: "invalid" },
    managed([]),
    managed([asset(1), asset(1)]),
    managed([{ ...asset(1), assetId: " " }]),
    managed([{ ...asset(1), caption: "}}" }]),
    managed(series(50, asset)),
    managed(series(51, asset)),
  ].map((media) => ({ ...active, media })),
  ...[
    { mode: "other", maximumLatenessMs: null },
    { mode: "hold", maximumLatenessMs: null },
    { mode: "hold", maximumLatenessMs: -1 },
    { mode: "hold" },
    { mode: "send_when_ready", maximumLatenessMs: 0 },
    { mode: "send_when_ready", maximumLatenessMs: Number.MAX_SAFE_INTEGER + 1 },
  ].map((latePolicy) => ({ ...active, latePolicy })),
];
const preference = (field, trigger) =>
  add("preferences", { settings: { ...settings, [field]: trigger } });
add("preferences", { settings });
preference("schemaVersion", 2);
for (const field of ["initial", "additions"]) {
  for (const trigger of variants) preference(field, trigger);
  for (const key of [selected, missing]) {
    for (const patch of [
      { destinationOverrides: { [key]: active.template.blocks } },
      {
        destinationCustomizations: {
          [key]: { presentation: { title: "automatic" } },
        },
      },
    ]) {
      const template = { ...active.template, ...patch };
      preference(field, { ...active, template });
      preference(field, {
        ...active,
        followUp: {
          ...active,
          enabled: true,
          template,
          timing: {
            mode: "delay_after_parent",
            timeZone: "UTC",
            durationMs: 0,
            anchor: { mode: "corresponding_destination" },
          },
        },
      });
    }
  }
  for (const enabled of [true, false]) {
    for (const destinations of [[first], [other], [], [first, first]]) {
      for (const anchor of [
        { mode: "corresponding_destination" },
        { mode: "first_successful_initial_delivery" },
        { mode: "parent_destination", destinationKey: selected },
        { mode: "parent_destination", destinationKey: missing },
        { mode: "invalid" },
      ]) {
        const timing = {
          mode: "delay_after_parent",
          timeZone: "UTC",
          durationMs: 1,
          anchor,
        };
        preference(field, {
          ...active,
          followUp: { ...active, enabled, destinations, timing },
        });
      }
    }
  }
}
const schedule = (timing) =>
  preference("initial", { ...settings.initial, timing });
for (const timeZone of [
  "UTC",
  "Asia/Kathmandu",
  "America/Winnipeg",
  "Invalid/Zone",
  "+04:00",
  "",
]) {
  schedule({ mode: "after_publication", timeZone });
}
for (const durationMs of [
  0,
  1,
  0.5,
  -1,
  Number.MAX_SAFE_INTEGER,
  Number.MAX_SAFE_INTEGER + 1,
]) {
  schedule({ mode: "delay_after_publication", timeZone: "UTC", durationMs });
}
schedule({ mode: "unknown" });
const absolute = (civilTime) => schedule({ mode: "at_time", civilTime });
for (const [timeZone, localDateTime] of [
  ["America/Winnipeg", "2025-11-02T01:15:00"],
  ["Australia/Lord_Howe", "2026-04-05T01:45:00"],
  ["Asia/Kathmandu", "2026-06-03T08:45:00"],
  ["UTC", "2028-02-29T22:05:10"],
]) {
  const input = { timeZone, localDateTime };
  for (const occurrence of ["earlier", "later"]) {
    const saved = resolveAnnouncementCivilTime({ ...input, occurrence });
    absolute(saved);
    absolute({ ...input, instant: saved.instant });
    absolute({ ...input, instant: saved.instant, occurrence });
    absolute({ ...saved, occurrence, offsetMinutes: 10 });
    absolute({ ...saved, occurrence: "invalid" });
    absolute({ ...saved, instant: now });
    absolute({ ...saved, instant: "no-zone" });
  }
}
for (const localDateTime of [
  "2025-03-09T02:15:00",
  "2026-02-29T10:00:00",
  "2025-11-02T01:15",
  "2025-11-02T01:15:60",
]) {
  absolute({ timeZone: "America/Winnipeg", localDateTime, instant: now });
}

// Serialized identity and tuple order must survive a host change. Input
// records can include unrelated metadata that must stay out of a binding.
const source = {
  provider: "local",
  accountId: "creator",
  connectionId: "native:creator",
  targetId: "works",
  postType: "collection",
};
for (const key of Object.keys(source)) {
  for (const value of [
    "plain", "東京", "path/@?=", "one\"two", "back\\slash", "with space",
    "x".repeat(1000), "🪷".repeat(500), "x\u0085", "a\u2028b", "a\u2029b",
    undefined, null, 0, true, [], {}, "", "\n", "a\u007fb", "\uFEFFvalue",
    "value\u00a0", "x".repeat(1001), "🪷".repeat(501),
  ]) {
    add("destination", {
      binding: { ...source, [key]: value, internal: "never returned" },
    });
  }
}

// Resolve whole preference groups from the three stored revisions.
for (const timeZone of ["UTC", "Etc/UTC", "America/Winnipeg", "Asia/Kathmandu", "Not/AZone", ""])
  add("defaults", { timeZone });
const creatorLayer = { revision: 2, settings };
const resolve = (layers) => add("resolve", { layers });
resolve({ creator: creatorLayer });
for (const layer of ["creator", "collection", "release"]) {
  for (const revision of [0, -1, 1.5, "1", null, Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER + 1])
    resolve({ creator: creatorLayer, [layer]: { ...(layer === "creator" ? creatorLayer : { patch: {} }), revision } });
}
for (const kind of ["initial", "additions"]) {
  for (const group of [
    ...Object.entries(active).map(([key, value]) => ({ [key]: value })),
    { ...active }, { ...active, behaviour: "automatic" }, { unknown: null },
    { behaviour: "unavailable" }, { template: null }, { media: managed([asset(1)]) },
    { timing: { mode: "after_publication", timeZone: "America/Winnipeg" } },
    { completion: { mode: "unknown" } }, { timing: { mode: "pending" } },
  ]) {
    const patch = { [kind]: group };
    const creator = { ...creatorLayer, settings: { ...settings, [kind]: active } };
    resolve({ creator, collection: { revision: 3, patch } });
    resolve({ creator, release: { revision: 5, patch } });
    resolve({
      creator,
      collection: { revision: 3, patch },
      release: { revision: 7, patch: { [kind]: { ...active, template: null } } },
    });
  }
}

for (const timing of [
  settings.initial.timing,
  { mode: "delay_after_publication", durationMs: 0, timeZone: "UTC" },
  { mode: "delay_after_parent", durationMs: 60000, timeZone: "Asia/Tokyo" },
  { mode: "delay_after_parent", durationMs: -1, timeZone: "UTC" },
  { mode: "after_publication", timeZone: "Wrong/Zone" },
  { mode: "missing" },
]) {
  for (const latePolicy of [
    settings.initial.latePolicy,
    { mode: "send_when_ready", maximumLatenessMs: null },
    { mode: "hold", maximumLatenessMs: 0 },
    { mode: "hold", maximumLatenessMs: -1 },
    { mode: "send_when_ready" },
    { mode: "unknown", maximumLatenessMs: null },
  ]) add("schedule", { timing, latePolicy });
}

function original(input) {
  switch (input.operation) {
    case "destination": {
      const { provider, accountId, connectionId, targetId, postType } = input.binding;
      return {
        binding: { provider, accountId, connectionId, targetId, postType },
        key: announcementDestinationKey(input.binding),
      };
    }
    case "defaults":
      return defaultCollectionAnnouncementPreferences(input.timeZone);
    case "resolve":
      return resolveCollectionAnnouncementPreferences(input.layers);
    case "schedule":
      validateAnnouncementTiming(input.timing);
      validateAnnouncementLatePolicy(input.latePolicy);
      return null;
    case "preferences":
      validateCollectionAnnouncementPreferences(input.settings);
      return null;
    case "create":
      return createAnnouncementPlan(input.fields);
    case "evaluate":
      return evaluateAnnouncementPlan(input);
    case "row":
      return announcementLogicalRow(input.plan);
    case "reserve":
      return reserveAnnouncementMaterialization(
        input.plan,
        input.expectedRevision,
        input.now,
        input.announcementId,
      );
    case "complete":
      return completeAnnouncementMaterialization(
        input.plan,
        input.expectedRevision,
        input.announcementId,
        input.now,
      );
    case "send":
      assertAnnouncementSendEligible(input);
      return null;
    case "aggregate":
      return aggregateAnnouncementSteps(input.expected, input.steps);
    case "replace":
      return replaceUnsentAnnouncementSteps(input);
    default:
      throw new Error("Unknown operation");
  }
}
const inputs = JSON.parse(JSON.stringify(cases));
const expected = inputs.map((row) => {
  try {
    return { result: original(row) };
  } catch (error) {
    if (!error.code) throw error;
    return { error: error.code, message: error.message };
  }
});
const result = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--example",
    "plans",
    "--manifest-path",
    "rust/packages/collection-release/Cargo.toml",
  ],
  {
    input: JSON.stringify(inputs),
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  },
);
if (result.error) throw result.error;
assert.equal(result.status, 0, result.stderr);
const actual = JSON.parse(result.stdout);
assert.equal(actual.length, expected.length);
for (const [index, row] of JSON.parse(JSON.stringify(expected)).entries())
  assert.deepEqual(
    actual[index],
    row,
    "case " + index + " " + inputs[index].operation,
  );
console.log(
  "Matched",
  inputs.length,
  "announcement plan cases including",
  expected.filter((row) => row.error).length,
  "denials.",
);
