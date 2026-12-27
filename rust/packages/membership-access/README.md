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
