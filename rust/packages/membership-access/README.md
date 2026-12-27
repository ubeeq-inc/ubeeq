# Membership access

This Rust library checks existing membership evidence for one resource.
It performs no network calls or writes. Use it after the host resolves the
actor, current tenant, home cell, Creator and target from trusted records.

- `matches_selection` implements the tier or benefit matching rule in
  `@ubeeq/integrations`. An empty selector list matches any verified member.
  This predicate alone does not authorize a read.
- `Group::accepts` checks the mapping and source against the group.
  The host supplies provider availability and its treatment of temporary
  errors. An inactive or held mapping cannot confer access.
- `Viewer::expiry` requires a linked account, matching scope, active grant,
  current mapping version, consistent source and group, and a future expiry.
  Use one clock and time unit for the complete decision.
- `Viewer::decide` takes every assignment for the selected resource.
  Only an active group explicitly allowing previews can yield
  `PublicPreview`. A full read needs a current grant. Multiple grants
  use the latest valid expiry. No matching grant yields a denial.

Load the records from a consistent snapshot. Preserve the trusted scope of
each record and reject incomplete or ambiguous joins. Keep missing and
archived assignments restricted. Recheck the revision, the grant expiry,
the authenticated session and the host's safety and delivery rules before
serving a resource. This decision never authorizes a different resource,
delivery mode or actor.

Run `cargo test --locked --manifest-path rust/packages/membership-access/Cargo.toml`.
After building the integration package, run
`node scripts/verify-membership-access-rust.mjs` for the selector comparison.

## Manual companion posts

`companion::Work` checks readiness for a human to create a post and link it
back to an existing Work. The host supplies the verified editor, the Work's
tenant, cell and Creator, and the native live or scheduled publications in
stable order. Exclude external destinations. A scheduled publication permits
configuration. Preparing the task requires a current Work, a live canonical
URL, a campaign controlled by the editor and matching tier or benefit IDs.

Use `visible` before listing an existing task. Use `map` before associating
an existing remote post reference. Resolve any previous Work from the same
snapshot and verify the same editor can update it. Use `Previous::Missing`
only for confirmed absence. Reject ambiguous identities and failed lookups.
Commit the association, task change, audit and idempotency receipt together
under current authorization and revision checks.

This module provides no remote post creation, content delivery, credentials
or access grants. Keep presentation text, preview URL policy and the choice
of accepted native destinations in the host.

## Expiry and rechecks

Use `maintenance::plan` from a trusted worker on a complete, versioned
snapshot of one tenant and home cell. Supply records with their verified
partition and a single comparison clock. A grant stops authorizing access
at its deadline even if the worker has not run yet. An unexpired grant
with a due recheck and a newly linked account may select the same account.
Only its first occurrence is returned.

Persist each grant expiry and its audit atomically. Remove only expired
unused attempts and completed delivery records whose retention period has
ended. Keep evidence of submitted exchanges and unfinished work. Recheck
the source revision before committing. After a partial batch or a lost
response, reload the snapshot and recompute the plan.

The returned account IDs are candidates for internal work. Verify the
current account binding, Creator authority and provider scope before any
recheck. These decisions do not authorize a provider request or grant
access, and health reads must remain free of storage mutations.

## Connection settings and disconnect

Use `connection::Connection::owned` with the verified account and its
complete campaign inventory. `selection` limits capability names to the
host's supported set and validates every selected campaign against the
connection. Selection alone cannot grant permission or enable a remote
operation.

For a disconnect, supply mappings, grants and authorization attempts
from the same tenant and home cell. Verify current management access
to every affected Creator before applying the plan. Disable delivery and
clear the credential. Cancel unused attempts and fence submitted exchanges
without discarding their receipts. Disable the selected campaign bindings,
revoke only their active grants and append an audit in the same guarded
write. An external revocation requires its own authorized operation.
Never infer a remote effect from the local disconnect.

## Saved post references

`Work::map_reference` verifies the source, current editor and prior
association, even without a companion task. Pass authoritative evidence for
any previous Work. Check both Creators when moving a reference. A lookup
failure cannot stand in for a missing Work.

`Work::resolve_reference` accepts only title and description. Keep the
returned order for the response. A nonempty selection advances the Work
revision once. An empty selection only acknowledges the source. The host
must guard both source metadata and the current Work revision before
committing.

`Post::import` distinguishes a mapped Work, an unambiguous existing origin
and a new draft. Pass the complete set of matching source identities within
the authorized Creator. Block ambiguous or deleted matches for review.
Reserve a slug from the entire history with `reference::available_slug`.
Commit the Work, association, optional external reference, audit and replay
receipt atomically. A reference import neither copies source bytes nor
grants publication rights.
