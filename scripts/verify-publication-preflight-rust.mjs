// Cross-check both public contracts without credentials or network access.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  evaluateFanvueRightsEligibility,
  preflightIntegrationPublication,
} from "../packages/integrations/dist/index.js";

const cases = [],
  expected = [];
const policy = {
  label: "Destination",
  announce: true,
  publish: { image: true, video: false, carousel: true },
  aiLabel: { carouselPrecision: "whole-carousel" },
  limits: {
    media: {
      maximumItems: 2,
      maximumCaptionCharacters: 1000,
      maximumBytes: 1_572_864,
      allowedMimeTypes: ["image/*", "video/mp4"],
    },
    access: {
      requiresRightsAttestation: true,
      requiresAdultAttestation: true,
      requiresConsentAttestation: true,
    },
  },
};
const review = (fields = {}, capability = policy) => {
  const input = { platform: "fixture", ...fields };
  cases.push({ review: [input, capability] });
  expected.push(preflightIntegrationPublication(input, capability));
};
const publication = {
  mediaTypes: ["carousel", "image", "image"],
  aiDisclosures: ["none", "none", "ai-generated"],
  itemCount: 2,
  caption: "🌅".repeat(500),
  bytes: 1_572_864,
  mimeTypes: ["image/avif", "video/mp4"],
};
review();
review(publication);
review({ ...publication, admission: {} });
review({
  ...publication,
  admission: {
    connectionState: "connected",
    requiredScopes: ["post"],
    grantedScopes: ["read", "post"],
    rightsAttested: true,
    adultAttested: true,
    consentAttested: true,
  },
});
review(
  { ...publication, mediaTypes: ["video", "image", "other", "video"] },
  { ...policy, limits: {} },
);
review(
  { ...publication, itemCount: 1, caption: "short", bytes: 1 },
  {
    ...policy,
    limits: {
      media: {
        maximumItems: 0,
        maximumCaptionCharacters: 0,
        maximumBytes: 0,
        allowedMimeTypes: [],
      },
    },
  },
);
for (const intent of ["publish", "announce"])
  for (const carouselPrecision of ["per-item", "whole-carousel", "none"])
    for (const connectionState of [
      undefined,
      "connected",
      "rate_limited",
      "temporarily_unavailable",
      "authentication_required",
      "disabled",
      "attention",
    ]) {
      review(
        {
          ...publication,
          intent,
          mediaTypes: ["carousel", "unknown", "video", "unknown"],
          itemCount: 3,
          caption: publication.caption + "!",
          mimeTypes: ["images/png", "video/mp4"],
          bytes: publication.bytes + 1,
          admission: {
            connectionState,
            requiredScopes: ["publish", "publish"],
            grantedScopes: ["read"],
            policyBlocked: true,
            rightsAttested: false,
          },
        },
        {
          ...policy,
          announce: false,
          aiLabel: { carouselPrecision },
          limits: {
            ...policy.limits,
            rollout: { state: "configuration_required" },
          },
        },
      );
    }
const reviewCount = cases.length;
const fields = [
  "ownershipAttested",
  "everyParticipantAdultAttested",
  "consentAttested",
  "aiGenerated",
  "aiDisclosureConfirmed",
  "realPersonLikenessCleared",
  "activeSafetyHold",
  "mediaSupported",
];
for (const platformPolicy of [
  "ELIGIBLE",
  "CREATOR_OWNED_REQUIRED",
  "PLATFORM_INELIGIBLE",
])
  for (const connectionMode of ["CREATOR_OWNED", "STUDIO_MANAGED"])
    for (let bits = 0; bits < 2 ** fields.length; bits++) {
      const facts = {
        platformPolicy,
        connectionMode,
        ...Object.fromEntries(
          fields.map((key, i) => [key, Boolean(bits & (1 << i))]),
        ),
      };
      cases.push({ fanvue: facts });
      expected.push(evaluateFanvueRightsEligibility(facts));
    }
const replies = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/publication-preflight/Cargo.toml",
      "--example",
      "compare",
    ],
    {
      cwd: fileURLToPath(new URL("../", import.meta.url)),
      input: JSON.stringify(cases),
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
      env: { ...process.env, CARGO_NET_OFFLINE: "true" },
    },
  ),
);
assert.equal(replies.length, expected.length);
for (const [index, entry] of expected.entries()) {
  assert.deepEqual(replies[index], entry, "Review mismatch in case " + index);
}
console.log(
  "Matched",
  reviewCount,
  "publication reviews and",
  cases.length - reviewCount,
  "Fanvue rights decisions.",
);
