# Read-only compatible host

This Rust library implements the server-side inventory contract shared
with `@ubeeq/integrations` and `@ubeeq/persistence`. An application can
mount the three exported paths. The library registers no routes or
profiles on its own.

- `GET /.well-known/ubeeq` advertises protocol 1.0, an operator-configured
  sign-in endpoint and the single `inventory.read` capability. Supply all
  settings together. Absent settings disable this host. Partial or invalid
  settings are an error. Use `Exposure::PublicHttps` unless running in an
  explicitly local development environment. Never populate these fields
  from a request. This library makes no network requests.
- `GET /ubeeq/v1/capabilities` returns the authenticated account, selected
  space, instance and available capability. The application verifies the
  current session, active space, management authority, home cell and export
  policy. Bind a target to the trusted tenant and actor on each request.
- `GET /ubeeq/v1/inventory` accepts one `remoteSpaceId` and optional
  `limit` and `cursor` parameters. Reject repeated scalar parameters.
  The default page size is 50 and the maximum is 100. Use the page's
  position and size in a tenant- and space-scoped read. Reload authoritative
  records when paging a secondary index. Use the last evaluated position
  for continuation, even when filtering leaves no items. Recheck access
  and export policy for the Works before sending a response.

Cursors are opaque pagination hints. They confer no access. Decode both
existing field orders and generate the index adapter's field order.
The projector returns only the Work identifier, revision as a string,
title, kind, status and update time. It skips deleted or out-of-scope
rows, rejects malformed projected values and never grants file access.
Use `Cache-Control: no-store` on all three routes, including errors.

Run the following checks from the repository root after `npm ci` and
`npm run build`.

```sh
cargo test --locked --manifest-path rust/packages/compatible-host/Cargo.toml
node scripts/verify-compatible-host-rust-parity.mjs
```

The comparison uses generated local metadata. It tests the wire format
and leaves authentication, storage and policy qualification to each host.
