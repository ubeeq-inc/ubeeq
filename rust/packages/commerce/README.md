# Commerce access transactions

The default `access` feature preserves JSON insertion order for collection
revisions and gift identities. Account-only hosts that require sorted JSON
maps for other persisted hashes should set `default-features = false` on
both Commerce crates. Cargo unifies features across the dependency graph.
Do not enable `access` elsewhere in a host that depends on sorted maps.


This crate implements the database transaction in `CommerceService.myAccess`
and the customer update in `attachAccountCustomer`. See the
[local adapter](../../adapters/local-commerce) for a SQLite implementation.

## Caller responsibilities

Resolve the current, active member and their Commerce subject through a
trusted account service. Attach an email only after verifying the association
between that user, address and subject. Never accept those values directly
from request parameters. The host authenticates the caller and supplies the current account,
subject and profile repositories to `member::resolve`. Use the configured
account namespace, owner, username prefix and identity provider. Resolve
legacy configuration before passing these settings to the crate.

The resolver reuses a unique member association or matches a verified
address to a unique existing Commerce customer. An unverified account
without an association keeps its original subject. Only a persisted
pending profile birth permits conditional profile creation. Recovery
preserves its original ID and timestamp. Missing committed and legacy
profiles require separate recovery.

The resolver checks the account and subject again after profile work.
The final transaction verifies the same association, preserves concurrent
password metadata and commits the birth and customer attachment together.
Host profile writes remain separate from the Commerce transaction.

For deployments with dynamic collection preparation, run the collection
refresh before the access transaction. The transaction reads the latest
persisted contents using the original billing class, owner and environment.
It does not call a content provider.

## Storage contract

Use one isolated deployment transaction with read-your-writes semantics.
Return rows in ID order. Preserve the property order of stored benefit
objects when decoding JSON because grant identifiers hash the original
JSON representation. Inserts enforce record and secondary key uniqueness.
Reject changes of owner, deployment or environment. Roll back every change
on failure and expose results only after a successful commit.

Access can claim pending gifts, create packages, enqueue delivery jobs
and append claim audits. A retry after commit observes claimed gifts and
does not repeat their effects. The host must authorize each requested
resource against the returned grants. The asset projection omits private
object identifiers and source metadata.

## Dynamic collection access

Use the local adapter's `access_with_refresh` when the host supplies a
collection source. A host implementing another store should follow the
same transaction boundaries.

1. Resolve `refresh::candidates` in a short transaction for the authenticated
   Commerce subject. Candidates include active purchases, existing gifts
   and pending gifts addressed to a verified email. Logical offer IDs are
   grouped within the deployment, owner and environment.
2. Acquire the host storage guard for the candidate. Read `refresh::latest`
   in a new transaction. Check eligibility and prepare the current contents
   outside the database transaction, keeping the guard until commit.
3. Use `contents::prepare` for image collections sold as one-time purchases.
   Bind its catalogue to the correct tenant and Creator, including current
   policy, source reads and private storage. The default preparer skips
   billing offers. A host with a subscription content provider may supply
   its own reviewed preparation result.
4. Commit changed contents with `refresh::apply` in one transaction. The
   latest offer ID must still match. New content versions retain the
   financial version. Existing active purchase and gift periods receive
   updated assets. Removed benefits are marked for restoration if they
   return within an active period.
5. On a refresh error, roll back and record `refresh::failed` in a separate
   transaction. It rate limits operational audits and deduplicates daily
   notifications. Propagate errors recording the failure. Finally run
   `my_access` on committed state.

A matching content revision skips byte reads. Changed revisions can
write objects before the final catalogue checks. Storage must retain
evidence of successful and ambiguous writes, support replay of identical
objects and reconcile any remaining unreferenced objects separately.
The Commerce transaction cannot roll back external storage.

For content-addressed storage, the default
`Catalogue::put_private_version` calls `put_private` and keeps the checksum
version. A versioned store must override it to return the immutable ID of
the accepted object on both creation and recovery. The version is part of
the serialized asset identity. Empty and null version IDs stop preparation.
An unchanged source revision skips storage, so changing the adapter does
not repair previously stored references.

The catalogue adapter must preserve source storage metadata and property
order. Revisions and private asset IDs use the serialized Node contract.

## Customer sessions

`member::session::resolve_auth` verifies an existing session, customer and
member association, checks live account and profile evidence, then compares
the stored records again after the authority calls. The host supplies the
tenant-bound `SessionAuthority`, including current provider configuration
checks and ordinary customer eligibility. The returned subject has no
roles and only the commerce.customer scope. The host must still check
resource ownership for each operation.

The session parser accepts one nonempty ID and one nonempty secret separated
by a single dot. All session operations reject trailing components, including
empty ones. Session and customer records must belong to the same live owner.
`IdentityMigrationRequired` and `PasswordRecoveryRequired` block access until
provider state is reconciled.

Session resolution recovers acknowledged password changes under the
host's password authority. Local recovery requires a matching durable
receipt. A provider without receipt lookup can use a recorded Cognito
acknowledgement. A missing or conflicting receipt leaves an uncertain
operation unresolved. Rust never resubmits a password during recovery.
The applied receipt persists independently of completion. Completion
uses a fresh member comparison and commits sibling session revocations
in the same transaction. If a sibling initiated recovery, the final
session check rejects that credential. Initial setup retains siblings.

Hosts implementing `resolve_auth` must support transactional `Revocation`.
The default authority hooks refuse recovery.

### Local passwords

Use `member::session::credentials::Passwords` with a local password
authority. Sign-in consumes a single-use proof under the SDK writer.
Login and change attempts use deployment-scoped Commerce rate records.
The default limit is five attempts in 15 minutes. Supply the existing
action names through `RateKeys` if the host uses custom names.

Initial setup requires a session issued within 15 minutes. A change
requires the previous password and revokes other sessions. The optional
`localWriter` field in the version 1 password intent identifies writes
prepared inside the local SDK transaction. For `atomic_receipt_v1` only,
a subsequent exclusive writer can establish rollback by rechecking the
absence of the receipt and the unchanged setup state before marking an
intent `not_applied`. The provider must retain receipts and never apply an
operation outside its original writer. Legacy intents, unknown outcomes
and remote provider operations cannot use this exception.

New error variants distinguish invalid credentials, password requirements,
setup conflicts, expired sign-in freshness and rate limits. Consumers
matching every error must handle them. Managed password mutation and
sign-in are outside this local provider implementation.

For local credential exchange, `issue_local` requires a `LocalAuthority` that
holds verified SDK session and password authority through the accepting
write. Association preparation precedes the guard and can persist on failure.
The adapter signs each session with the configured Commerce token key and
persists only the secret hash. The caller must keep returned tokens private.
A legacy local password hash requires explicit migration.

### Account requests

`member::session::AccountRequest` defines the five account operations for
hosts. Pass a bearer credential for reads, sign-out, initial password setup
and password changes. Missing or non-string fields become `None`. Never
select setup when a change request is missing its current password.
`account_for_session` exposes only the user ID, username, display name,
email and password setup flag. Sign-in also requires a trusted transport
source. The additional source limit is 30 attempts per minute and includes
requests with missing credentials. Hosts supply a stable rate action key.

### Managed customer passwords

For Cognito use `Passwords::update_managed` with a
`ManagedPasswordAuthority`. The host must authenticate the provider user
and call the supplied acceptance callback before sending a password write.
The callback rechecks the exact Commerce session, current account and
profile, persists a prepared operation and rechecks after publication.
Other password writers must observe this operation before proceeding.

Return `ProviderOutcome::Applied` with the original effect, including the
operation ID and provider request ID when supplied. Use `Rejected` only
when the provider explicitly refused the mutation. Ambiguous transport
failures require `Unknown`. Recovery can complete an acknowledged effect
without sending another provider request. An unacknowledged prepared or
unknown operation requires reconciliation. No local receipt or rollback
can be inferred for a remote provider.

A completed change revokes sibling Commerce sessions. Setup retains them
and requires a session issued within the previous fifteen minutes. Direct
password sign-in remains local-only. Managed customers use their existing
provider sign-in flow.

### Commerce account session binding

For hosts with a separate profile store, `member::session::binding::account_binding`
returns the user, Commerce subject, email, password assurance and setup flag
from a single transaction. It verifies the credential, expiration, customer
link, owner, provider and member identity. Unresolved password mutations
block the read. The host must verify current profile and authorization
policy and recheck the binding after external reads. Use the full account
authority for password changes and provider-backed authorization.

### Verified email sessions

`member::session::email::redeem` accepts a login ID and secret. The stored login
determines the address and subject. Implement `Registration` with current
account checks and conditional private profile creation. A pending profile
intent survives retries. The final transaction consumes the link, binds the
customer and issues a session together. Supply a trusted clock and a deployment
HMAC-SHA256 signer returning unpadded base64url.

`member::session::email::begin` accepts an address and optional customer return
path. It charges the normalized address limit and stores the 15-minute login
proof digest and pending `login_email` job together. A delivery worker needs
the same deployment signer to reconstruct the secret. Ambiguous recovery
returns the ordinary queued response without selecting an account.
`context` requires a valid proof and host checks for both storefront scope
and offer eligibility. It exposes only the public title and preserves the link.

### Delivering proof mail

`mail::run_next` claims one due login, purchase claim or verification message
for five minutes. It rechecks the proof, ownership and lease before handing the
message to the host. Expired, missing and consumed proofs require no send.
The host must supply a trusted public base URL, the same deployment signer used
to create the proof and a relay that durably deduplicates by `idempotencyKey`.
Keep recipient addresses, messages and links out of logs.

Return `Accepted` only on acknowledgement. A rejection records
`mail_delivery_unavailable`. An uncertain response records
`mail_delivery_unknown` in the existing job error field. Both retry with the
same job ID and exponential backoff capped at 900 seconds. A stale worker cannot
complete a replacement lease. The returned job ID indicates processing, while
the persisted job state records the outcome.

### Customer recovery

`member::session::recovery::execute` starts and verifies recovery email
proofs, resends claims for eligible purchases and redeems a claim. The host
authenticates the user and checks the current profile and roles before use.
Supply a member credential or the authenticated user and standard subject
returned by `member::resolve`. Never take either identity from the body.

A proof denial still charges the subject's rate window. A resend supersedes
prior claims for the purchase. Redemption verifies the buyer address and
purchase scope, then transfers the purchase and grants, consumes the proof
and appends audit evidence in one transaction. A conflicting grant rolls
back the transfer. The existing delivery worker handles the queued proofs.

### Customer profiles

Use `member::session::customer_profile::execute` with the same authenticated
actor as recovery. The read returns the bound Commerce customer. Discord
retries are charged per subject and queued once per eligible scope. Apply
`http_limit` at the transport boundary using the gateway source address.

Erasure requires an explicit customer request and a transaction implementing
`Erasure`. An unsettled subscription returns `CancelSubscriptions`. Otherwise
the transaction invalidates sessions and proofs, revokes grants, redacts
contact fields and records per-scope audit evidence. It retains purchases,
payments, member associations and customer uniqueness. This operation does
not delete the identity provider account.

## Authenticated customer library

With `access` enabled, call `member::session::library::read` with the
authenticated actor, the tenant's repository and a trusted
`refresh::CollectionSource`. Both views check the account binding before
preparation and again in the transaction that claims pending gifts. A failed
refresh records the failure and uses the last committed contents.

`View::History` projects purchases before claiming gifts and reading the
customer's gift history. File labels come from the content version when
available. Hosts can append publicly visible collection metadata from the
original offer after applying current publication policy. `View::Access`
returns active grants and the matching assets within each creator and
environment, omitting private object identifiers and source details.
The lower-level `history` and `my_access` functions require a resolved
subject and a caller-managed transaction after collection refresh.

## Private downloads and customer galleries

The access feature exposes `member::session::download::Links`. Bind its
base URL and signing secret to the current deployment. Authorize inside a
transaction with the current actor. The returned HMAC link expires in five
minutes. Treat it as a bearer credential and exclude it from logs.

Resolve the link again before delivery. Verify current policy and storage
availability for every package source and the selected asset, check the
byte length and checksum, and repeat resolution after external reads.
Only the HTTP disposition and verified content may leave the trusted host.
Use the same customer binding after collection refresh when selecting a
purchase or gift gallery. Render with the currently visible cover if present.
The local adapter fixture compares the complete HTML against the shared
website viewer and verifies signed URLs against the reference service.

### Private gallery cache

The access feature exposes `member::session::download::cache::rendition`.
Pass an authorized private image, an encoder recipe identifier, a scoped
private store and callbacks for reading the original and generating both
WebP sizes. Change the recipe when the transform or codec changes. The
manifest is published after both objects and binds the source, recipe,
lengths and SHA-256 checksums. Missing or inconsistent entries cause a
fresh verified read. The cache is disposable and grants no access. Hosts
must recheck policy and authorization even on a hit, limit concurrent
decodes and enforce the supplied read limits before buffering.

### Member checkout status and capture

Call `member::session::checkout::execute` with a verified actor inside a
deployment transaction. Return 404 for a missing result. Status includes
the member's purchases, associated payment evidence, the current gallery
purchase when eligible and the purchase page when its offer still exists.
Capture returns the checkout state for a 202 response. A pending checkout
schedules its deterministic capture job or makes a failed or pending job
due immediately. Running and completed jobs remain untouched. The worker
must use the checkout's persisted capture request ID for provider retries.
A queued request does not establish that payment succeeded.

### Subscription cancellation

The access feature exposes `member::session::subscription::cancel`. Supply
the current actor and a provider callback. Verify the pinned merchant,
subscription, checkout reference and plan before allowing cancellation.
Check the provider state on every retry. A confirmed cancellation or expiry
records the existing `subscription.cancel` audit action once and marks the
subscription cancelled without revoking already paid access.

Before sending a cancellation, the service appends a scoped
`subscription.cancel.request` audit record. A definitive rejection adds
`subscription.cancel.rejected` and permits a later attempt. A crash or
ambiguous result leaves the request outstanding. Further requests only
observe the remote state until it is terminal. If it stays active, manual
reconciliation is required. Preserve these audit records across upgrades.

### One-time capture dispatch

`capture::run_next` claims a single due capture job under a five-minute
lease. Supply a host that checks current eligibility, observes the original
provider order, sends the persisted capture request ID when authorized and
settles independently verified evidence in the supplied transaction.
The host must validate every payment identity and apply the ledger,
purchase, entitlement and notification effects atomically. Never perform
network calls in settlement.

Keep the append-only `capture.request` audit intact. Its deterministic ID
makes retries read-only after the first send reservation, even after lease
expiry or a lost reply. If a reservation exists and the remote order stays
approved without evidence, manual reconciliation is required. Preserve
the original checkout and request ID. The dispatch interface alone does
not enable a payment worker.

### Checkout settlement

The access feature exposes `settlement::reconcile` for independently
verified payment evidence belonging to an existing checkout. Supply the
current checkout, a single transaction, and the scoped verified event ID
when processing a notification. Never use an incoming webhook body as
payment evidence. Purchases remain bound to the financial offer version.
Collection access follows the latest scoped contents. Full refunds and
reversals revoke entitlements. Replays preserve completed refunds and
append reconciliation audits.

Capture hosts can use `settlement::settle_capture` inside the worker's
settlement transaction. It requires atomic merchant verification through
`Transaction::record_verified_payment`. The default returns a storage
error so existing implementations compile and roll back unsupported
settlements. The DynamoDB adapter verifies the stored payment, checkout
and connection before updating the connection revision and audit.
One-time payments with multiple capture IDs go to review. Erased members
cannot receive new grants. Use `settlement::package_size` to check the
portable ZIP limit before charging.

The local fixture compares payment, refund,
grant, package, delivery and audit rows with the Node implementation.

### Verified webhook inbox

Call `webhook::accept_verified` only after provider verification. Read
the connection in the same transaction and compare it with the snapshot
used during verification. The AWS adapter exposes `webhook_connection`
and `check_webhook_connection` for this purpose. Roll back on any error.
The event and pending job share the SHA-256 ID of the JSON array containing
connection ID, environment and provider event ID. Duplicate deliveries
preserve the original payload and its 30-day expiry. A worker still needs
to reconcile independent payment evidence before granting access.

### Event processing

With the access feature, call `webhook::claim` in a transaction. Commit
before calling the provider. Use `Claim::request` to distinguish events
that require independent evidence. Match and recheck the exact connection
before calling `complete` in a new transaction. Roll back on any error
and use `retry` in a separate transaction. A stale lease cannot commit.

Approval schedules one capture. An approval reversal fails an unsettled
order. Payment events settle against the checkout under the same tenant,
creator, environment and connection. An expired
payload requires a separate recheck. Unknown event types grant no access.

### External purchases

Use `Claim::complete_with_claims` to settle payments without a checkout.
Supply the same HMAC-SHA256 signer as member recovery and mail delivery,
returning unpadded base64url. A signing failure rolls back the purchase,
grants and payment. Hosts using `complete` still require a known checkout.

A prior payment pins its offer version. Otherwise the merchant's stored
mapping takes precedence over an unambiguous, previously validated offer.
Withdrawal does not invalidate a proven mapping. Missing or ambiguous
mappings, unsupported configurations, amount mismatches and absent buyer
emails require review. No checkout or customer is fabricated.

An eligible purchase creates unassigned grants, one 24-hour claim and a
mail job. Only the token hash is stored. Redemption requires the buyer's
verified email. Full refunds and reversals revoke grants even after
redemption. The local fixture compares settlement with the Node service
and exercises redemption using a claim issued by Rust.

### External mappings and periodic checks

Use `mapping::Validation::prepare` with a trusted creator management decision.
Fetch independent capture evidence for the same connection. Fence the original
authorization and credential snapshots when calling `commit`. A validated
mapping queues a payment check. Only settlement can grant access.

Call `reconciliation::schedule` with a batch bound and recent-payment window,
then claim a job, read the provider outside the transaction, and complete or
retry under its lease. Approved orders without evidence queue capture only.
Order creation remains a separate worker responsibility.

### Provider order creation

Persist the checkout with its immutable reference and call
`creation::enqueue` in the same transaction. The reconciliation scheduler
also repairs missing creation jobs. Claim a lease, check product eligibility,
read the original credentials and call the provider outside the transaction.
Fence publication against both the lease and connection revision. A retry
more than five hours after creation moves the order to review. Only verified
settlement can grant access. The first provider-confirmed merchant may bind
an unbound connection. A merchant already specified by the offer must match.

### Checkout submission

Use `member::session::checkout::submission::execute` with the authenticated
actor and a trusted policy callback. The callback validates the creator and
offer and returns the included child collection IDs eligible for ownership
discounts. Never use client-supplied ownership information. Permanent gallery
access to one child saves 20 percent, and two or more save 25 percent.
Billing and external offers are excluded.

The host maps a quote to HTTP 200 and submission to HTTP 202. Implement
`Transaction::checkout_connection` and `Transaction::insert_checkout` to
accept orders. Both default to a storage error. The checkout and both unique
reservations must commit with the creation job. A changed expected price
rolls back gift claims. A repeated key returns the original order even if
the offer has since changed. A key reused for another version conflicts.

### Public storefront

Use `storefront::discover` after validating the creator and environment.
Supply an inspection callback for current policy and public collection
metadata. Only the latest published version of each family is eligible.
A hidden latest version suppresses the entire family. Discovery rechecks
publication after inspection, projects public fields and reads the stored
connection before advertising checkout or automatic external fulfillment.

`storefront::preview` is a server-side storage lookup. Never return its raw
record. Validate the source and storage path, verify the bytes and recheck
the current preview permission before delivery.

### Creator management

With the access feature, authorize a management actor from trusted host identity
and current creator membership. Recheck read permission before returning history
and fence role changes in the same commit as visibility writes. Withdrawal
affects the selected financial version in one deployment, creator, environment
and offer series. The AWS adapter's management feature adds connection status
and scoped audit history without exposing credential references or job leases.

### Offer publication

Validate the input and check current creator and catalogue eligibility before
calling the manager in a guarded transaction. The authenticated deployment,
owner and connection snapshot are host inputs. Preserve command field order
for compatibility with existing request hashes. Retry a lost response with
the same request ID and unchanged command. External links accept only URL
and mapping ID. Payment evidence must go through mapping validation.

Publication inserts a new version, withdraws earlier versions, records the
audit event and reconciles active access and package jobs atomically. The
original purchase or gift continues to reference its financial version.

### Private creator uploads

Use the creator storage lock across environments and guard both writes with
current management permissions. Reserve before writing to private storage.
The asset remains in the preparing state with `uploadPending: true` and
counts against quota until the host verifies the object and confirms it.
An uncertain write must be retried with the same command. Never clear a
reservation solely because an acknowledgement was lost.

The optional request ID selects a stable asset per creator and environment.
Without it, identical bytes, label and preview selection reuse the same ID.
Retries never re-enable disabled assets. Public previews require a distinct
image derivative. Availability changes also update dependent package states.

### Reviewed collection publication

Expand volumes in the host and pass ordered work IDs and revisions for every
selected gallery to `contents::prepare_reviewed`. Verify creator authority and
hold the storage lock across preparation and publication. The callback must
reserve the source asset, write and verify private bytes, then confirm the
asset. A stale review blocks publication even if storage writes succeeded.
Recheck the volume expansion and payment connection before committing.

### Creator support

Gift creation requires the original collection offer and a current, eligible
content snapshot. Refresh under the creator lock and pass the checked version
into the guarded write. Request IDs are scoped to creator and environment.
Gift email uses the deterministic delivery job ID. The worker skips revoked
gifts and never includes a customer credential in the message.

Purchase support commands use the same persistent rate records as the
existing service. Resending a claim invalidates previous unused proofs.
Only a trusted deployment signer may supply the proof signature. Manual
grants and revocations require a reason and record an audit entry.

## Discord role jobs

The access feature exposes `discord::schedule` and `discord::tick` for
periodic role comparisons and leased delivery. The worker checks active grants
across creators within one deployment and preserves pre-existing roles.
Use a durable role lock shared across creators. The [bot adapter](../../integrations/discord)
describes host wiring. Implementations matching the public `Ephemeral` enum
exhaustively must handle `DiscordRole` for cleanup after customer erasure.

## Discord authorization

Use `member::session::discord::Session` with the authenticated customer.
Guard creator operations with fresh membership checks for the selected
owner. Sign the state payload with the deployment HMAC key and return
the authorization and installation URLs. Inspect the callback state to
recover the owner, recheck creator access, then commit consumption before
the single provider exchange. Failed exchanges require fresh authorization.

A customer link queues affected role scopes. Creator setup uses a separate
ten-minute session. Keep the OAuth access token encrypted in a cell-local
vault under a unique, expiring reference. Validate guild permissions, roles
and invitation with the provider before committing configuration. An
environment conflict leaves the existing guild intact.

Configuration records an audit event and consumes a staged setup in the same
transaction. Revoke its credential, then call `Setup::removed`. Periodically
retry `Setup::cleanup` for expired or consumed sessions. The optional
`consumedAt` field prevents replay during cleanup. Hosts matching `Ephemeral`
exhaustively must handle the new `DiscordSetup` case.

### PayPal connection management

Hold the creator and environment lease across reservation, provider work and
completion. Commit only successful decisions. Recheck creator permissions on
each interactive write. Store secrets in a private vault and return only the
receipt's public status. Complete against the original receipt so late replies
cannot overwrite newer configuration. Retry retired credential deletion before
acknowledging removal. Maintenance rechecks migration deadlines and unresolved
subscriptions under the same lease.

### Immutable upload confirmations

For versioned storage, call `Manager::confirm_upload_version` with the
provider version verified for the reserved key, checksum, MIME type and byte
length. This applies to direct uploads and initial reviewed collections.
An uncertain write leaves the reservation pending until verified. A retry
returns the original receipt and cannot switch the asset to another version.
Content-addressed stores can continue using `Manager::confirm_upload`.

## Creator offer review

Use `management::Manager::review_offer` after checking the actor's current
Creator permissions. Select the exact published version. The returned
`OfferReview` separates the payment projection used in a private review
fingerprint from the private asset records needed for eligibility checks.
Verify the deployment environment, Creator status, holds, file safety and
current collection relationships before accepting the review. The host must
guard this read and those checks through any dependent write and repeat them
before activation. Never use this internal evidence as a storefront response.

A missing, retired or inaccessible offer returns no evidence. An unavailable
connection, a merchant mismatch or an invalid private file blocks the review.
No payment credentials enter the connection projection. No record is changed.

## Private package delivery

With the `access` feature, `package::run_next` claims one due package
through the existing delivery lease. The caller supplies a repository,
`package::Host`, worker name and UTC clock. The host must hold the
creator storage lock shared by both environments, fence writes against
lock loss and recheck the current creator and source policies. Copy only
the reviewed immutable private versions. A job grants no download rights.

The writer orders STORE entries by the generated identifier and sanitized
label. It preserves the 100 UTF-16 unit limit, checks each length and
SHA-256 digest, writes a CRC and checks the final ZIP size before storage.
Identifiers are single ASCII filename components of up to 256 bytes.
Duplicate entries and unsafe names cannot reach storage. Use empty,
private seekable scratch space with enough room for the expected archive.
Discard it on every exit.

Before the first upload the worker records the exact archive length and
checksum on the existing unavailable or preparing asset. Its object ID
remains empty. Include this reservation in storage usage after an
interruption or failed response. A retry with the same digest can use the
same reservation even when the creator is at capacity. A changed archive
requires review. Never reclaim bytes based solely on a failed job.

The host must inspect the deterministic private key, reuse only an
identical verified version and create conditionally on absence. Resolve
a lost response by checking the stored type, length, checksum and version.
Return an opaque immutable version. On success a single fenced transaction
records the version and makes the asset available, the package ready and
the job complete. Rights to download still depend on the original sources
and current grant. The worker leaves the existing offer, grant and payment
records unchanged.

After `npm run build`, run
`cargo test --locked --manifest-path rust/adapters/local-commerce/Cargo.toml --test package`.
The comparison uses disposable SQLite databases and the Node Commerce
service with local private storage. It checks ZIP bytes, read order, rows,
deadlines, replay and failures. Additional cases cover lock loss, faults
on either side of commit, changed source and offer records, denied policy
and missing upload acknowledgements. Storage hosts must separately verify
their own authorization, object service and deployment wiring.

## Mixed Commerce queues

Use `queue::next` with the current transaction, UTC time and enabled job
kinds to select one worker per turn. It compares due times across all
supported jobs and considers a running job only when its lease expires.
Ties preserve the repository order. The result grants no authority. The
selected worker must claim a current job under its own lease. Never record
a job ID from an earlier observation. `discord::run_next` returns the
actual ID with the outcome. The original `discord::tick` still returns
the outcome only.

`mail::run_next` keeps its proof and gift behavior. Use
`mail::run_next_with_notices` to include creator delivery notices. This
requires a deployment signer and an idempotent relay. The current support
contact comes from the newest offer in the job's deployment, creator and
environment. A missing contact means no message. The notice contains a
creator dashboard link and no customer or purchase details.

An outstanding notice can carry an optional `noticeFingerprint` on its
job. This is the SHA-256 digest of the signed, scoped message identity.
Persist it before sending. Never store the body or address on the job.
A replay must match this fingerprint and use the same relay key. If the
recipient, signing key or message changes, hold the retry for review.
Preserve the original signing key while jobs are pending. An accepted
completion removes the fingerprint. An expired lease cannot finish a job.
Deploy hosts with the same writer rules before enabling this option.

Run `cargo test --locked --manifest-path rust/adapters/local-commerce/Cargo.toml --test queue`
after the Node build. The local comparison uses the Node service and
SQLite with a simulated relay. It covers recipient selection, ordering,
disabled jobs, replay, lost replies, expired leases and contact changes.

## Periodic Commerce maintenance

With the `access` feature, call `queue::maintenance::schedule` in one
transaction before selecting a job. Use a trusted UTC clock. The default
reconciliation batch admits up to 100 new jobs, with a 30-day payment
window. Enable optional role scheduling only when supported by the host.
Role checks use a separate batch of up to 100. Run credential revocation
outside this transaction and retain the reference until revocation succeeds.

A non-completed job older than 15 minutes triggers an audit at most once
per hour per owner and environment, with one creator notice per UTC day.
Use `mail::run_next_with_notices` to deliver it. The queue and rate windows
are durable across retries. No new record type is needed.

The scheduler removes expired sessions and logins, expired or used email
proofs, claims and OAuth state, and system rate counters older than 24
hours. It strips expired raw event bodies while retaining the receipt.
It deliberately preserves historical audits past the previous 365-day
cutoff. Hosts must account for this storage and apply any separately
approved retention policy outside the scheduler.

Adapters implement `queue::maintenance::Store` alongside ephemeral
erasure. Verify the expiry receipt against the same transaction before
deleting a counter and its unique keys. A conflict rolls back the entire
pass. Run `cargo test --locked --manifest-path rust/adapters/local-commerce/Cargo.toml --test maintenance`
after the Node build to compare independent SQLite stores, including
cutoffs, mixed scopes, repeat runs and transaction rollback.
