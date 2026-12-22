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

## Organization directory

The `directory` module prepares membership and invitation decisions in a
metadata-only directory. A host can expose workspace activation separately.
Issuing or accepting a directory invitation cannot grant workspace access.

Pass normalized addresses and the current verified account to this API.
Use organization and membership records in the public core shape, without
internal storage fields. Scope every lookup to the tenant and cell. Load
all members including ended memberships, and reject incomplete joins. Load
the account's active and suspended memberships for limits, and count only
unexpired pending invitations against the invitation limit.

Use a fresh random token on issuance and resend. Supply only the digest to
the library. Persist the invitation, captured issuer revision and immutable
audit in the same transaction. Derive the decline indicator from that audit.
Store changes with conditions covering all membership and invitation
inventory, active account evidence and actor authority used to authorize
the operation. A stale writer must repeat authorization on a fresh snapshot.
Use a scoped command receipt to prevent a retry from minting a new token or
sending a second message after an ambiguous outcome.

Return the `response` projection of a change. Never expose the private
invitation record, digest, delivery secret or internal recovery metadata.
A recipient needs both a verified matching address and proof of the current
invitation to accept or decline. Recheck the issuer at acceptance.

## Local checks

From the repository root, install with `npm ci` and build the TypeScript
comparison with `npm run build --workspace @ubeeq/core`. Run
`cargo test --locked --manifest-path rust/packages/organizations/Cargo.toml`
and `node scripts/verify-organizations-rust-parity.mjs`. The comparison
uses a local batch of synthetic records. Never supply real invitations or
credentials to the example.
