# Content workflow reads

This Rust library reads version 1 content workflow drafts, reusable presets
and their complete version history. It implements the editor projections and
portable export contract without networking, storage or a JavaScript runtime.

The host must authenticate the caller, select one tenant, Creator and cell,
and authorize the read. Check physical record keys and scope before calling
`Scope::new`. Keep settings and authoring data private and recheck authority
before sending a response. Some records such as presets carry no tenant
field, so only the host can identify their partition.

- `workflows` returns the editor's summaries in reverse update order, with
  stable ties. Use canonical UTC timestamps and supply rows in storage order.
- `workflow` reads one private draft and suggests grouping and preview pairs.
  A suggestion never links assets, grants access or triggers publication.
- `presets` accepts the current preset partition or, with an ID, the version
  partition. Revisions are sorted numerically for history requests.
- `export` needs the entire version partition in storage order. It drops
  cancelled drafts, review and actor authority, delivery bindings, release
  times, follow-ups, defaults and offer references. Restore requires fresh
  validation and binding. The archive still includes private authored content.

Inputs are persisted workflow documents validated on admission. This library
does not authorize restores or validate arbitrary incoming editor patches.
Schema mismatches and invalid projections fail without echoing the input.
Do not store credentials or storage capabilities in author-controlled fields.

## Local checks

Use Node 22.5 or newer and a Rust 2024 toolchain from the repository root.

```sh
npm ci
npm run build
cargo test --locked --manifest-path rust/packages/content-workflows/Cargo.toml
node scripts/verify-content-workflows-rust-parity.mjs
```

The comparison uses synthetic records and the original TypeScript workflow
service. No provider, data store or credentials are required.
