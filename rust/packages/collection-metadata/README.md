# Collection metadata

This Rust library implements the field, graph and proposal rules in
`packages/core/src/collection-metadata.ts`. It works on a private JSON
snapshot with trusted ID and UTC clock ports. The host supplies all storage, signing keys
and network access.

- Read the existing collection, metadata state and graph within one
  tenant, Creator and home cell. Check the caller and the actor recorded on
  each connection against current permissions. Supply adapter capabilities
  and fresh observations from trusted host code.
- `metadata_snapshot` and `plan_metadata` distinguish missing observations
  from explicit clears. A paused connection keeps its writer reservation.
  A stale baseline or unavailable automatic baseline requires review.
  Only fields selected on the connection enter a proposal.
- `assert_editable_metadata` checks source ownership. Apply saved patches
  to a copy with `apply_native_metadata`. The prior public projection,
  membership, order and access settings stay separate. Verify referenced
  assets and rendition keys before persistence. A remote reference cannot
  be stored directly as a local cover.
- Reserve routes in the scoped graph and validate revision increments
  before the host's conditional transaction. Check all source revisions,
  organization ownership, actor grants and the command receipt in the same
  commit. A proposal, hash or graph calculation never authorizes a write.

The identity encoding preserves the original server's en-US key sort,
numeric property enumeration, ECMAScript numbers and UTF-8 JSON bytes.
A null description hashes like empty text. The native cover timestamp
does not affect the field hash. Consumers must retain an absent metadata
revision in a proposal key even though the visible revision defaults to
zero. The planner rejects mismatched endpoint identities and cross-collection
reuse of a reserved connection ID. Invalid counters and non-string cover
keys fail closed.

## Local checks

From the repository root after installing and building the workspaces,
run `cargo test --locked --manifest-path rust/packages/collection-metadata/Cargo.toml`
and `node scripts/verify-collection-metadata-rust.mjs`. The example binary
accepts only local test fixtures. No live platform or storage is needed.

## Metadata commands

Use `service::execute` for initialize, relate, refresh, configure-preview,
propose, copy-preview, apply, reject, pause, resume and detach. Implement
`service::Host` against trusted current records in one tenant, Creator and
home cell. Supply read-only adapters and sanitized errors, including for
reads on behalf of a saved authorizer. Validate every endpoint binding
and cover reference. A native publication change updates the independent
presentation map. It never invokes a provider or publishes a Work.

A successful plan holds the private working state, any updated collection
and graph, the original graph revision, result ID and the set of actors
whose permission must remain valid. The set includes actors successfully
checked before an adapter read that subsequently failed. Preserve failures
such as a paused refresh and the resulting audit event. Discard any working
copy on error. A preview of a route change checks the graph without acquiring
a reservation. Once a change is approved the host must recheck the graph
and commit it with the other changes.

The host owns the lease and idempotency receipt. Bind a stable command ID
to the operation, body, caller and resource. Recheck authority on replay.
Require the expected metadata, collection, organization and graph revisions.
Increment the metadata state revision and append the command receipt before
calling `validate_metadata_commit`. Conditionally persist the plan and audit
entries in one transaction or reject the entire update. These functions
do not schedule background work or sign import requests.

Run `node scripts/verify-collection-metadata-commands-rust.mjs` for command
and transition comparisons with deterministic local observations. Include
the existing field and graph suite when changing this service.

## Native profile changes

Use `service::prepare_native_edit` for an authorized local title,
description or saved cover change. Pass the current collection, its
metadata state and the requested metadata fields. Verify the cover
reference and its ownership in the host. Equivalent fields return
`None` without a proposal. When a field changes, the plan keeps the
previous public projection, initializes any existing publication
snapshots and records the native edit. This path creates no new links.

Only activated destination connections with current authority can
produce outgoing proposals. The same approval, observation and retry
rules apply as for an accepted incoming change. An archived collection
can receive a local edit only while all routes are inactive. Deleted
collections cannot be edited.

Check current authority for the actor and all returned authorization
actors again when committing. Guard every input revision and endpoint
observation. Save the returned collection, metadata, audit and any
enclosing command receipt together, advancing the stored metadata
state revision once. No remote write is performed by this library.

## Request handling

Use `service::requests::Request` for an HTTP command. Authenticate the
session, check feature availability and management access and resolve the
collection by its complete scope. Acquire a fenced lease before loading
its current metadata. A command key must be a nonempty string of at most
200 UTF-16 units. The header takes precedence. Command identity covers
the operation and payload, with revision preconditions checked separately.
A new receipt also carries `actorId`. Existing receipts without an actor
remain readable after authorization. Prevent receipt mutation or reuse.

On `Decision::Commit` the plan already includes the next state revision and
receipt. Apply the same conditional transaction required by the lower-level
planner above. Resolve uncertain commits by reloading the receipt. For a
rejected approval use `blocked` only under the original valid lease, with
freshly loaded state and the original safe error. Never save the rejected
working copy. Render the private view on the committed snapshot for both
first delivery and replay. Include `Cache-Control: private, no-store` and
resolve authorized covers through the host. Return only sanitized errors.

## Metadata imports

`service::import` signs a private, metadata-only review for four minutes
with HMAC-SHA256 and unpadded base64url. Supply an independent, high-entropy
server key. Tokens **contain plaintext**. Keep previews out of logs, public
caches and background messages. The current review also binds purpose,
tenant, home cell and selected gallery. Refresh any outstanding older
previews. The maximum encoded size is 512 KiB. Enforce smaller storage and
transport limits in the host when necessary.

Check current membership and the assigned account at review and again on
save. The host must bind all external reads to its trusted endpoint registry.
The planner verifies the reviewed snapshot against a fresh observation,
including the title when it is taken implicitly from the preview. It creates
a private draft and preserves provenance. The host must require absence
of both target records and check graph ownership and permissions in the
same transaction. Neither a preview nor a retry authorizes publication.
Completed commands can replay after preview expiry. Use the identical
request body and key, and check current scope and actor before responding.

Run `node scripts/verify-collection-metadata-requests-rust.mjs` after the
build to compare request results, receipt replay, view projections and
signed imports with local fixtures. No network access is required.

## Endpoints and publishing review

Use `service::catalog::Directory` with the authorized Creator, tenant and
home cell. Supply a complete projection of current assignments per account,
its gallery inventory and the Creator's publication destinations. Omit
tokens, application secrets and unrelated account data. If an account has
assignment rows they take precedence over its historical Creator fields.
Treat failed or incomplete reads as failures. An empty list is authoritative.
Reject a changed assignment, remote subject or destination before commit.

A native observation first looks up the presentation saved for this exact
destination. A connected website that cannot separate metadata from draft
content reports unavailable fields. A platform read uses `FreshRead` with
a verified account and a remote folder identifier. Do not pass a local
inventory ID to the provider. Bind any prefetched results to the current
request, verified actor and account. Preserve missing fields separately
from explicit clears and include only the allowed raw cells.

`catalog::review::Review` compares a Creator's publishing targets. Check
read permission before invoking it, independently of the feature switch
for metadata writes. Derive `can_manage` from active membership. The
DeviantArt comparison hides editing controls for Featured, preserves
the order of mappings, merges duplicate destinations and distinguishes
pending jobs, missing covers, changed sources and unknown evidence.
Use only authorized, display-safe job projections and preview URLs.
The comparison issues no provider writes and creates no proposals.

Run the package's locked tests for local coverage of account assignment,
cross-cell rejection, public links, destinations, folder reads, overrides,
job precedence and sanitized partial failures. Hosts supply the outbound
transport, token renewal and current authorization checks.
