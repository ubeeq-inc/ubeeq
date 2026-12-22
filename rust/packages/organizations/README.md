# Organization and workspace rules

This unpublished crate follows the JSON contracts in
`packages/core/src/organizations.ts`. It prepares changes and evaluates
permissions without a JavaScript service. The caller supplies time, verified
identities and the records from one tenant and cell. Pass the same time zone
as the original host when accepting dates without a UTC offset.

- Create an organization and its first owner in the same transaction.
- Resolve a workspace's personal or organizational ownership before checking
  capabilities. Recheck the current organization, membership and grant at
  execution. A billing role grants no workspace capabilities.
- Bind an invitation to the current inviter, verified recipient address,
  digest and expiry. Supply the complete current set of workspace owners,
  keyed uniquely by workspace ID. Commit the accepted invitation, membership
  and ordered grants together. Keep the invitation private. Return only a
  redacted projection to the recipient.
- Lock the active owner set while validating and applying a membership
  change. Recheck revisions and both authorities when committing a transfer.
  Recent authentication and readiness come from trusted host decisions.

Use the original typed wire formats. Load IDs, role assignments, verification
facts and revision counters from trusted sources. Reject out-of-range
revisions before persistence. Operations preserve domain errors and proposal
shapes. The host still owns request validation, idempotency, storage
conditions, append-only audit and durable delivery.

## Local checks

From the repository root, install with `npm ci` and build the TypeScript
comparison with `npm run build --workspace @ubeeq/core`. Run
`cargo test --locked --manifest-path rust/packages/organizations/Cargo.toml`
and `node scripts/verify-organizations-rust-parity.mjs`. The comparison
uses a local batch of synthetic records. Never supply real invitations or
credentials to the example.
