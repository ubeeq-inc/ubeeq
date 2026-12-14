# Website hosting for Rust workers

This unpublished crate implements Netlify draft promotion and Cloudflare Pages
Direct Upload with read-only recovery for root HTTPS sites. It also checks the public
release marker, a sample of generated paths and the missing-page response.
It does not provision sites, manage domains or disable serving.

## Netlify worker contract

1. Authorize the tenant, creator, cell and target. Supply a connected OAuth
   credential for that target to `netlify::Api`. Bind the journal to the
   approved generation, execution lease and retained artifact digest.
2. Pass verified files including the release marker to `netlify::prepare`.
   The provider requires SHA-1 for missing-file selection. Retain the original
   signed or digest-verified artifact for retries.
3. Implement `Journal::begin_draft` with a durable conditional reservation.
   Persist the marker and previous live release before creation. Save the
   resulting draft ID before file transfers. Recheck authorization and the
   lease on every upload. If creation may have succeeded without returning
   an ID, reconcile the draft or require operator review before another POST.
4. Resume a retained draft by passing the saved checkpoint. Use
   `Journal::arm` to atomically reauthorize and mark activation started
   before the restore request. Once armed, use only `netlify::reconcile`
   on recovery, including after a lost response. A false result leaves the
   outcome unresolved.
5. Confirm the association immediately before `probe::verify`. Pass
   `PublicHttp` a host policy implementing `AuthorizeAddress` that approves
   the destination and resolves a permitted IP for each request. This client
   pins the approved address, disables redirects and uses no OAuth token.
   Keep pending verification separate from confirmed public serving. Commit
   the result under the same scope and generation checks.

## Cloudflare Pages worker contract

Bind a restricted API token and a durable `pages::Journal` to the approved
account, project, tenant, creator, cell, generation and execution lease. Use
`pages::publish` with the immutable artifact and its 64-character hexadecimal
marker. Validate the connection before each request. Asset transfers use a
temporary JWT. Only the deployment form carries `_headers` and `_redirects`.

Implement `arm` as a conditional transition recording the attempt ID, marker
and manifest before sending the deployment. Persist the returned ID in
`save`. If a worker loses the response or fails to save the ID, use
`pages::reconcile` with the original attempt. Never repeat an armed POST.
Without a saved ID, recovery requires one matching production deployment
among the last 100. Keep ownership if the outcome remains unknown or pending.
Recheck the public marker and paths through `probe::verify` before committing
the live pointer. Rollback uses a new attempt with a retained artifact.

## Local validation

Run `cargo test --locked` in this directory. From the repository root after
`npm ci` and `npm run build`, run `node scripts/verify-website-hosting-rust.mjs`.
The latter runs the ignored wire comparisons against the TypeScript adapter.
Both use synthetic responses and require no credentials.
