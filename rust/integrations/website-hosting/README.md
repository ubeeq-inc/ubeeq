# Website hosting for Rust workers

This unpublished crate implements Netlify draft promotion and Cloudflare Pages
Direct Upload with read-only recovery for root HTTPS sites. It also checks the public
release marker, a sample of generated paths and the missing-page response.
The SFTP protocol supports publishing and removal on existing managed roots.
Hostinger supports resumable static archive uploads and deployment to an
approved website root. Provisioning and domain management remain separate.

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

## SFTP worker contract

Use `sftp::transport::connect` with the exact approved target, SHA256 host
key fingerprint, key credential and an `AuthorizeHost` implementation. The
installation must authorize the hostname, port and resolved IP. The transport
connects directly to that IP, checks the host key before authentication and
requests only the SFTP subsystem. It accepts encrypted client keys. Keep
credentials out of logs and checkpoints.

Use an exclusive writer for a dedicated directory with the approved ownership
marker. Initial adoption is separate. Before publishing, run
`Connection::validate` with a fresh nonce and the scoped journal. It checks
ownership and, for pointer mode, tests link replacement in a temporary
directory. Recovery must remain read-only. The protocol checks each path
component with lstat but cannot prevent another process from changing a
directory between operations.

Connection setup has a 15-second deadline. Operations have 30-second
deadlines, including each complete file transfer. Reads are bounded by
the caller's expected length and a 128 MiB cap. Close the connection when
finished. Reconcile after an interrupted activation on a fresh session.

Pass the verified artifact and the managed file list from the prior retained
release. Bind `Journal::guard` to the current lease and authorization. Implement
`Journal::arm` as a conditional reservation of the attempt, generation and
release ID. A failed or missing response after arming requires read-only
`reconcile` before making another decision.

- Pointer mode requires protected staging, a retained-assets mapping and
  atomic link replacement. Staging checks existing immutable files before
  reusing them. Removal points to an empty directory for the exact generation.
- In-place mode writes assets before pages and the marker last. On servers
  without atomic rename it verifies the staged bytes, checks ownership
  again and guards removal and promotion separately. A failure between
  those operations can leave a missing file. A lost rename response never
  triggers a second rename. Cleanup uses the managed list, preserving
  content-addressed assets across publication and removing managed files
  on unpublish. An empty list cannot establish removal.

Use `probe::verify` or `probe::verify_removed` after the association check.
Only a 404 or 410 at the public marker confirms removal. Preserve the prior
serving pointer in durable state when the outcome is uncertain.

## Hostinger worker contract

Use `hostinger::publish` for a publish or rollback with a verified retained ZIP.
Bind the account, API token, domain, hosting username, acknowledged adoption
mode, previous release, artifact digest and attempt to the execution lease.
Supply the configured archive limit and any additional approved upload hosts.
Use `Http` with an address policy that checks public DNS results on every
request. The upload endpoint receives only the temporary session keys.
Serialize calls for the same credential across workers and respect provider
retry delays. The built-in transport spaces sequential control requests by
one second and disables redirects, proxies and automatic retries.

The journal must conditionally save the archive name, original start time,
confirmed byte offset, completion flag and deployment reservation. Map these
to the existing checkpoint data fields `archive`, `uploadStartedAt` (ISO time),
`offset`, `uploaded` and `deployRequested` (string values). Preserve the original
preparation time across retries. Record `requestedAt` when arming. Never store
a session URL or session keys. An interrupted upload uses HEAD to check the
remote length and offset before sending more bytes. A changed identity,
expired upload or conflicting root needs review.

After arming, including on ambiguous failures, use only `hostinger::reconcile`.
A successful publish call still requires public confirmation. The reader
must implement `PublicReader::content` to compare sampled public GET bodies
with the approved files. Each read is capped at 8 MiB. The default method
fails closed for readers that only support HEAD and marker requests. Advance the
serving pointer to the artifact marker only when the evidence confirms it.
Removal requires operator action.

## Local validation

Run `cargo test --locked` in this directory. From the repository root after
`npm ci` and `npm run build`, run `node scripts/verify-website-hosting-rust.mjs`.
The latter runs the ignored wire comparisons against the TypeScript adapter.
The SFTP comparison uses in-memory sessions to check complete remote trees
after publish and removal in both modes. A second fixture starts an SSH server
on loopback with ephemeral keys and an in-memory filesystem. It exercises
denied egress, incorrect pins, key authentication, bounded reads, pointer
replacement and in-place operation without the OpenSSH rename extension.
Tests require no personal credentials or external servers.
