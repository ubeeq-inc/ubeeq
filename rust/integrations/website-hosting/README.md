# Website hosting for Rust workers

This unpublished crate implements Netlify draft preparation, promotion and
read-only reconciliation for a root HTTPS site. It also checks the public
release marker, a sample of generated paths and the missing-page response.
It does not provision sites, manage domains or disable serving.

## Worker contract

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

## Local validation

Run `cargo test --locked` in this directory. From the repository root after
`npm ci` and `npm run build`, run `node scripts/verify-website-hosting-rust.mjs`.
The latter runs the ignored wire comparison against the TypeScript adapter.
Both use synthetic responses and require no credentials.
