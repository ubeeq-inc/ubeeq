// Compare the public TypeScript contract against the Rust proposal builders.
// All identities, digests and snapshots are local synthetic data.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as core from "../packages/core/dist/index.js";
process.env.TZ = "UTC";
const cases = [];
const add = (op, input) => cases.push({ op, input: structuredClone(input) });
const now = "2026-02-01T10:00:00.001Z";
const create = {
  organizationId: "group",
  membershipId: "first",
  creatorUserId: "founder",
  displayName: "\uFEFF  Papers \t",
  now,
};
const { organization, ownerMembership } =
  core.prepareOrganizationCreation(create);
const membership = {
  ...ownerMembership,
  id: "guest",
  userId: "user",
  role: "member",
  revision: 7,
};
const ownership = {
  ownerOrganizationId: "group",
  workspaceId: "space",
  revision: 3,
};
const personal = {
  workspaceId: "space",
  personalOwnerUserId: "user",
  revision: 5,
};
const grant = {
  id: "right",
  workspaceId: "space",
  membershipId: membership.id,
  role: "manager",
  revision: 1,
};
const roles = ["owner", "administrator", "member", "billing_manager"];
const grants = ["manager", "publisher", "editor", "viewer"];
const status = ["active", "ended", "suspended"];
const capabilities = [
  "read",
  "edit",
  "download_original",
  "publish",
  "manage_connections",
  "manage_schedules",
  "export",
  "delete_content",
  "assign_workspace_roles",
  "invalid",
];
for (const patch of [
  {},
  { slug: "paper" },
  { organizationId: "" },
  { creatorUserId: "" },
  { membershipId: "" },
  { displayName: " \t\uFEFF\n" },
  { displayName: "\u0085 Notebook\u3000" },
  { now: "invalid" },
  { now: "2026-01-31T04:00:00-06:00" },
]) {
  add("prepareOrganizationCreation", { ...create, ...patch });
}
const brokenOwners = [
  {},
  { ...ownership, ...personal },
  { ...ownership, revision: 0 },
  { ...personal, revision: 2.5 },
  { ...personal, personalOwnerUserId: "\uFEFF" },
  { ...ownership, personalOwnerUserId: null },
  { ...ownership, ownerOrganizationId: " " },
  { ...ownership, workspaceId: "" },
  { ...ownership, revision: 2 ** 53 },
];
for (const o of [ownership, personal, ...brokenOwners])
  add("validateWorkspaceOwnership", o);
const access = {
  ownership,
  organization,
  membership,
  grant,
  actorUserId: "user",
  capability: "read",
};
function check(input) {
  for (const op of ["hasWorkspaceCapability", "requireWorkspaceCapability"])
    add(op, input);
}
for (const capability of capabilities) {
  check({ ...access, ownership: personal, capability });
  check({ ownership: personal, actorUserId: "other", capability });
  for (const role of roles) {
    for (const level of [...grants, "unknown"]) {
      check({
        ...access,
        capability,
        membership: { ...membership, role },
        grant: { ...grant, role: level },
      });
    }
  }
}
for (const v of brokenOwners) check({ ...access, ownership: v });
for (const state of ["suspended", "closing", "closed"])
  check({ ...access, organization: { ...organization, state } });
for (const patch of [
  { id: "other" },
  { organizationId: "other" },
  { userId: "other" },
  { revision: 0 },
  { status: "suspended" },
  { status: "ended" },
  { role: "unknown" },
]) {
  const changed = { ...access, membership: { ...membership, ...patch } };
  check(changed);
  add("validateWorkspaceGrant", changed);
}
for (const key of ["grant", "organization", "membership"]) {
  const input = { ...access };
  delete input[key];
  check(input);
}
for (const actorUserId of ["", "other", " \uFEFF"])
  check({ ...access, actorUserId });
for (const patch of [
  { id: "" },
  { workspaceId: "other" },
  { membershipId: "other" },
  { revision: 0 },
  { revision: 2 ** 53 },
  { role: "guest" },
]) {
  const changed = { ...access, grant: { ...grant, ...patch } };
  check(changed);
  add("validateWorkspaceGrant", changed);
}
for (const role of roles) {
  for (const level of grants)
    add("validateWorkspaceGrant", {
      ownership,
      grant: { ...grant, role: level },
      membership: { ...membership, role },
    });
}
const recipient = {
  userId: "user",
  normalizedVerifiedAddress: "invited@example.test",
  tokenHash: "fixture-digest",
};
const invitation = {
  id: "invite",
  organizationId: organization.id,
  inviterMembershipId: ownerMembership.id,
  normalizedRecipientAddress: recipient.normalizedVerifiedAddress,
  tokenHash: recipient.tokenHash,
  proposedRole: "member",
  proposedWorkspaceGrants: [
    { workspaceId: "space", role: "viewer" },
    { workspaceId: "second", role: "publisher" },
  ],
  expiresAt: "2026-02-01T10:00:00.002Z",
  state: "pending",
  revision: 3,
  metadata: { opaque: 1 },
};
const accept = {
  now,
  newMembershipId: "new",
  invitation,
  organization,
  recipient,
  inviter: ownerMembership,
  workspaceOwnership: [{ ...ownership, workspaceId: "second" }, ownership],
};
const invitationCase = (patch = {}) =>
  add("prepareInvitationAcceptance", { ...accept, ...patch });
invitationCase();
for (const patch of [
  { id: "" },
  { inviterMembershipId: "absent" },
  { revision: 0 },
  { organizationId: "other" },
  { tokenHash: "different" },
  { expiresAt: now },
  { expiresAt: "2026-02-01T03:59:59-06:00" },
  { expiresAt: "invalid" },
  { normalizedRecipientAddress: "wrong@example.test" },
  ...["accepted", "revoked", "expired"].map((state) => ({ state })),
]) {
  invitationCase({ invitation: { ...invitation, ...patch } });
}
for (const proposedRole of [...roles, "unknown"])
  for (const role of roles) {
    for (const proposedWorkspaceGrants of [
      [],
      invitation.proposedWorkspaceGrants,
    ]) {
      invitationCase({
        invitation: { ...invitation, proposedRole, proposedWorkspaceGrants },
        inviter: { ...ownerMembership, role },
      });
    }
  }
for (const proposedWorkspaceGrants of [
  [
    { workspaceId: "space", role: "viewer" },
    { workspaceId: "space", role: "manager" },
  ],
  [{ workspaceId: "space", role: "unknown" }],
  [{ workspaceId: "absent", role: "viewer" }],
])
  invitationCase({ invitation: { ...invitation, proposedWorkspaceGrants } });
for (const patch of [
  { status: "ended", id: "former" },
  { status: "active" },
  { status: "suspended" },
  { status: "ended", organizationId: "other" },
  { status: "ended", userId: "other" },
  { status: "ended", revision: 0 },
])
  invitationCase({ existingMembership: { ...membership, ...patch } });
for (const patch of [
  { now: "bad" },
  { newMembershipId: "" },
  { workspaceOwnership: [] },
  { workspaceOwnership: [personal] },
  { workspaceOwnership: [{ ...ownership, ownerOrganizationId: "other" }] },
  { organization: { ...organization, state: "closing" } },
  { organization: { ...organization, revision: 0 } },
  { inviter: { ...ownerMembership, status: "suspended" } },
  { inviter: { ...ownerMembership, organizationId: "other" } },
  { recipient: { ...recipient, tokenHash: "expired" } },
  {
    recipient: {
      ...recipient,
      normalizedVerifiedAddress: "other@example.test",
    },
  },
])
  invitationCase(patch);

const next = { ...membership, revision: 8 };
const change = {
  actor: ownerMembership,
  current: membership,
  next,
  activeOwnerCount: 1,
};
for (const role of roles)
  for (const from of roles)
    for (const to of roles) {
      for (const state of status) {
        add("validateMembershipChange", {
          ...change,
          actor: { ...ownerMembership, role },
          current: { ...membership, role: from },
          next: { ...next, role: to, status: state },
        });
      }
    }
for (const patch of [
  { actor: membership },
  { actor: { ...ownerMembership, status: "suspended" } },
  { current: { ...membership, status: "bad" } },
  { current: { ...membership, role: "owner" }, activeOwnerCount: 2 },
  ...[0, 1.5, 2 ** 53].map((activeOwnerCount) => ({ activeOwnerCount })),
  ...[
    { id: "other" },
    { organizationId: "other" },
    { userId: "other" },
    { role: "unknown" },
    { revision: 7 },
    { revision: 9 },
  ].map((patch) => ({ next: { ...next, ...patch } })),
])
  add("validateMembershipChange", { ...change, ...patch });

const plan = {
  id: "transfer",
  workspaceId: "space",
  workspaceRevision: personal.revision,
  personalOwnerUserId: "user",
  initiatedByUserId: "user",
  receivingOrganizationId: organization.id,
  receivingOrganizationRevision: 1,
  acceptedByOwnerMembershipId: ownerMembership.id,
  postTransferRole: "editor",
  state: "accepted",
};
const transfer = {
  plan,
  ownership: personal,
  organization,
  acceptingMembership: ownerMembership,
  recentAuthentication: true,
  dependenciesReady: true,
};
for (const patch of [
  {},
  { recentAuthentication: false },
  { dependenciesReady: false },
  { ownership },
  { organization: { ...organization, state: "closing" } },
  { organization: { ...organization, revision: 2 } },
  ...["administrator", "member", "billing_manager"].map((role) => ({
    acceptingMembership: { ...ownerMembership, role },
  })),
  { acceptingMembership: { ...ownerMembership, status: "ended" } },
  { acceptingMembership: { ...ownerMembership, organizationId: "other" } },
]) {
  add("validateOwnershipTransferCommit", { ...transfer, ...patch });
}
for (const patch of [
  { id: "" },
  { workspaceId: "other" },
  { workspaceRevision: 6 },
  { personalOwnerUserId: "other" },
  { initiatedByUserId: "other" },
  { receivingOrganizationId: "other" },
  { receivingOrganizationRevision: 0 },
  { acceptedByOwnerMembershipId: "other" },
  { postTransferRole: "bad" },
  { state: "committed" },
  { state: "planned" },
])
  add("validateOwnershipTransferCommit", {
    ...transfer,
    plan: { ...plan, ...patch },
  });

const driver = spawnSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--offline",
    "--locked",
    "--manifest-path",
    "rust/packages/organizations/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: JSON.stringify(cases),
    encoding: "utf8",
    maxBuffer: 4 * 1024 * 1024,
  },
);
assert.equal(driver.status, 0, driver.stderr);
const responses = JSON.parse(driver.stdout);
assert.equal(responses.length, cases.length);
const counts = new Map();
let denials = 0;
for (const [i, { op, input }] of cases.entries()) {
  let expected;
  try {
    const value =
      op === "validateWorkspaceGrant"
        ? core.validateWorkspaceGrant(
            input.grant,
            input.ownership,
            input.membership,
          )
        : core[op](input);
    expected = JSON.parse(JSON.stringify({ result: value ?? null }));
  } catch (error) {
    if (!(error instanceof core.OrganizationDomainError)) throw error;
    expected = { code: error.code, message: error.message };
    denials++;
  }
  const count = counts.get(op) ?? { pass: 0, error: 0 };
  count[expected.code ? "error" : "pass"]++;
  counts.set(op, count);
  assert.deepEqual(responses[i], expected, op + " case " + i);
}
assert.equal(counts.size, 8);
for (const [op, { pass, error }] of counts) assert.ok(pass && error, op);
console.log(
  "Compared",
  cases.length,
  "organization cases across eight operations, including",
  denials,
  "domain errors.",
);
