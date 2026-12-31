# DynamoDB Commerce records

`Store` implements encrypted Commerce record transactions and session
revocation. Supply the AWS SDK client, table, deployment ID, state encryption
secret and partition and sort key names from the trusted host configuration.
Use `pk` and `sk` for the default schema. The host must authorize the caller
and bind the deployment to its tenant and cell before opening the store.
Never derive these values from an HTTP credential.

The storage format matches the DynamoCommerceStore snapshot. Strongly
consistent queries follow HEAD and validate chunk numbering, SHA-256 and
AES-256-GCM authentication. Each mutation stages a new generation, then
conditionally publishes HEAD with a unique transaction token. A later
successful write can collect older generations and abandoned staging rows.
Cleanup is best effort. Logical revocation does not prove physical erasure.

Use `Store::transaction` for synchronous record operations inside an async
handler. Call `Store::repository` with the active Tokio runtime handle from
a bounded blocking worker to use the synchronous member repository.
Keep provider effects outside the callback. A stale revision requires a
fresh read and a new authorization decision. Only idempotent session
revocation automatically retries known conflicts. Storage errors may include
a lost response after commit. Reconcile durable state before retrying effects.

This adapter preserves connection and audit data in the snapshot. It does
not implement provider connection leasing. Record lists use ordinal ID
ordering. Callers that need locale-aware ordering must apply it explicitly.

## Local checks

After `npm ci` and `npm run build` at the workspace root, run
`cargo test --locked` here. The integration test uses both AWS SDKs with
synthetic credentials and a loopback server. It exercises pagination,
cross-language encryption, expiry, rollback, conflicting writers, lost
responses and revocation. Node is only used for the reference fixture.

## Cognito password authority

Enable the optional `cognito` feature to use `cognito::CognitoAuthority`
with the Commerce managed password protocol. Supply a `CustomerHost` that
checks the active profile, roles and Creator membership and verifies signed
access tokens for the same pool and client. Use a bounded blocking worker
with the host's Tokio handle. Keep the tenant and cell fixed throughout.

The adapter obtains a single-use provider permit, waits for durable Commerce
acceptance and only then sends the write. An uncertain provider result stays
unresolved until evidence supports reconciliation. Never replay a write on
the assumption that a missing acknowledgement means failure.

For verified email redemption, implement `RegistrationHost` on the customer
host. Check current roles and profile eligibility before registration and
create the private profile conditionally. Preserve existing profiles on retry.

## Collection storage coordination

Use `Store::storage_repository` inside a bounded Tokio blocking worker.
Pass its repository to the member library and the paired `StorageLocks`
to the collection source. Call `acquire` with the trusted offer in
`CollectionSource::lock` and return the guard. Keep all three on that worker.
The lock is scoped to deployment and creator. Both environments use the
live storage key to coordinate with the existing runtime. The lease lasts
60 seconds and renews every 15 seconds. Reads check the fence before return.
Snapshot publication checks token and expiry atomically with the revision.
Release is conditional on the token and expiry permits crash recovery.

Run the cross-language lease checks from the repository root with a local
DynamoDB emulator. The script creates and deletes one disposable table.

```sh
TEST_DYNAMODB_ENDPOINT=http://127.0.0.1:18756 node adapters/aws/scripts/verify-commerce-storage-lock.mjs
```

Use `Store::guarded_transaction` for changes requiring same-table authorization
snapshots. Supply 1–99 trusted condition checks on distinct non-commerce rows.
Checks run atomically with changed state publication. Read-only calls do not
evaluate them, so authorize callers before entering the transaction.

Use `Records::complete_creation` with the connection snapshot used by the
provider request. It publishes the first merchant binding, connection audit,
pending checkout and job completion in one transaction. Discard a stale
result and retry under the original checkout reference.

## Member access with collection refresh

Enable the existing `management` feature to use `Store::access_with_refresh`.
Run it on a blocking worker with a Tokio handle and a Commerce subject resolved
by the authenticated member service. Never use a caller-selected subject.
This feature enables insertion-ordered JSON for Commerce identifiers. Verify
the feature graph of consumers that also hash serialized records.

Implement `CollectionPreparation` with trusted eligibility checks and current
collection reads scoped to the offer's deployment, owner and environment.
The adapter pairs its repository with a renewable storage lease for each
candidate and checks the latest version before publishing. Preparation can
write private objects outside the transaction. Retain receipts for those
writes even when a later check fails. A failed refresh records a diagnostic
before resolving access against committed contents. A failed diagnostic
write aborts access. Pending gift claims and the access result share the
final encrypted snapshot transaction. Reauthenticate before retrying a
conflict.

After building the Node workspaces and fetching locked dependencies, run
the comparison from the repository root with DynamoDB Local on loopback.

```sh
TEST_DYNAMODB_ENDPOINT=http://127.0.0.1:18769 node adapters/aws/scripts/verify-commerce-access.mjs
```

The comparison uses synthetic prepared contents, tests lock contention,
and checks two access responses and persisted records against the local
service for refresh, restoration and invalid preparation. It does not
exercise real object storage or an HTTP authentication boundary.

## Checking a protected release

With the `management` feature enabled, call `Store::review_offer` with the
authorized Creator manager and the published version ID. The read includes the
payment account and attached private files from one authenticated generation.
Only the payment ID and optional merchant ID enter the connection projection.
Keep policy input and the condition private.

The returned DynamoDB condition binds the table and deployment HEAD to its
revision, generation prefix, checksum and part count. Include it once in each
transaction that relies on this evidence, together with the host's current
Creator, cell, policy and gallery conditions. Re-read and reauthorize after
any conflict. An absent result grants no permission. The read has no effect
on checkout, entitlements or release state.

After building the workspace, run
`node adapters/aws/scripts/verify-commerce-offer.mjs` with
`TEST_DYNAMODB_ENDPOINT` pointing to DynamoDB Local on 127.0.0.1. The fixture
seeds an encrypted offer, accepts the first guarded write, disables the
connection through the other adapter and verifies that the stale write leaves
no record.

## Retained credential checks

With the `management` feature, `Records::retained_credentials` builds a
membership check for one deployment. It covers current, pending and retired
payment credentials and every persisted role setup, including expired
records awaiting revocation. A missing ownership collection or malformed
entry fails the check. Never expose the result as a public lookup.

A host can skip protected objects during a vault sweep. An absent reference
only identifies a candidate. Restrict scans to a private deployment prefix,
use fresh, never-reassigned object IDs, verify age and body, recheck
ownership in a new transaction and fence removal on the observed object.
Leave uncertain cases in place for review. The adapter does not read or
remove vault objects.

## Scheduling merchant maintenance

With the `management` feature, a trusted scheduler may call
`Store::maintain_paypal` on its deployment's shared store with a host
`merchant::Vault` and a trusted UTC clock. The worker chooses one due
connection from persisted records. Each minute rotates the selection.
A pass inspects up to 20 retired references. Subsequent passes rotate
within longer lists. The `paypal-maintenance` audit actor has no HTTP
authority. An unbound host continues to own this work.

The worker uses the same owner and environment lease as interactive
connection changes. It checks unsettled orders and active subscriptions
again after reading the credential and when confirming a disconnect.
The host must check the lease immediately before a provider change,
discover existing registrations by exact callback and reconcile after
an uncertain result. Never send credentials to a callback. Configure
provider endpoints and a vault for one deployment at startup.

Use `merchant::Binding::from_ciphertext` and `Binding::verify` in the
creation transaction before the first immutable write. For an existing
key without a receipt the scheduler binds the first authenticated
observation. Only use that transition for keys whose history guarantees
they were never reassigned. A replacement predating the first observation
cannot be detected from a previously unbound reference.

The encrypted store gains an append-only `paymentCredentialObject`
record with schema version 1. Its ID is the unpadded base64url SHA-256
of the UTF-8 physical key. The object fingerprint uses the same encoding
over the bucket name, one zero byte and the exact encrypted payload.
The record binds deployment, owner, environment and connection. Preserve
these records across retries and after removal. Readable connections
and public response formats do not change.

Vault reads must authenticate the expected credential type. A confirmed
miss at the exact immutable key can settle a retirement. It cannot prove
a webhook is gone. A conditional failure, identity conflict or lost reply
keeps work pending and permits independent retirements to proceed. Report
only aggregate counts. Repository and lease failures abort the pass.
The lease cannot make external storage and repository changes atomic.
Do not infer historical object erasure or provider delivery from an audit.

Run `node adapters/aws/scripts/verify-commerce-retirement.mjs` against
DynamoDB Local. The test compares original and Rust records and audits,
checks the object encoding independently, and exercises competing leases,
migration, new subscriptions, conditional conflicts, shared references,
bounded pages and lost replies with synthetic services.

## Retiring payment credentials

Keep the connection lease and use an authorized manager for the owner,
deployment and provider environment. Allocate a fresh, immutable object
for each new credential. Before using a credential to remove a webhook,
call `Records::can_disconnect_paypal_credential` with the current removal
command. The managed adapter rejects a connection that
tries to reuse a retained reference with `connection_revision_conflict`.
No caller should supply a vault path.

For each reference in the receipt, observe the private payment object
and verify its identity. In a fresh, fenced transaction call
`Records::can_retire_paypal_credential` immediately before conditional
removal. It compares the complete receipt with the current connection
and counts every binding in the deployment. Duplicate markers, other
connections, unrelated owners and role setups all prevent revocation.
The core helper `Manager::connection_matches` checks only the manager
and receipt. It cannot establish exclusive ownership alone.

Use a conditional remove against the observed object. A replacement,
an unreadable object or an ambiguous delete leaves retirement pending.
Only after confirmed removal or authoritative absence submit
`Completion::Retired` through `Records::change_paypal` with the same
receipt under the lease. This rechecks ownership, appends a single audit
and returns the receipt needed for the next reference. A conflicting
acknowledgement keeps the previous record intact. The current-object
check cannot establish physical erasure of historical versions. The
vault and database do not share a transaction. Never reassign keys,
even after removal.

Run `node adapters/aws/scripts/verify-commerce-retirement.mjs` after
building with DynamoDB Local on loopback. The original cleanup can
revoke a credential referenced by another owner, pending connection or
role setup. The Rust comparison leaves those references and duplicate
claims pending, continues independent retirements, and checks replay
and audit history on both encrypted stores.

## Cleaning up expired role setups

With the `management` feature, a trusted worker can call
`Store::cleanup_discord_setups` once per minute with its deployment's
`setup::Vault`, a limit of 1 to 100 records and a clock. Selection starts
at a different position each minute when the backlog exceeds the limit.
Report only the counts. `remaining` counts due records outside this pass.
`conflicts` and `retryable` count selected records left for review or retry.

After a successful guild configuration, call
`Store::cleanup_consumed_discord_setup` with the pending setup that was
passed to `Session::configure`. The request can only revoke that setup.
`Setup::confirmed_consumption` requires the exact original fields and a
new consumption timestamp within the setup window and no later than the
current time. A missing row returns success without contacting storage.
A failed cleanup leaves the committed guild and its audit intact. Do
not retry the configuration. Let the scheduled worker retry cleanup.

`Setup::removed` now rejects a replacement even if its reference matches.
Callers can use the selected due row or the original pending row after
the exact consumption transition. Previously a matching reference and
an expired or consumed replacement were sufficient for removal.

The host must allocate a fresh object for each setup. Never attach a
previously issued reference to a new record, including while a revoke is
in flight. A lookup validates ownership, scope and purpose before issuing
an opaque ticket for the exact generation. Return `Absent` only for a
validated reference whose object is confirmed missing. Revoke conditionally
with that ticket. A timeout or lost reply retains the row for another lookup.

The original cleanup can revoke a credential still in use and delete a
replacement with the same ID. This worker checks other setup and payment
references before revocation and verifies the entire selected row again
before removal. A conflicting reference leaves the record for review and
allows unrelated work to continue. A conflict detected after revocation
cannot restore a vault object. Review the retained records before reuse.

Run `node adapters/aws/scripts/verify-commerce-setup-cleanup.mjs` with
the same loopback DynamoDB Local configuration as the access comparison.
It exercises the original service and the Rust worker against independent
encrypted tables and a simulated private vault. It also verifies cleanup
after authenticated guild configuration, including retries, an unrelated
expired setup, pending payments and replacements during lookup.

## Displaying published offer options

With the `management` feature, call `Store::published_offer_options`
after the host has verified the actor, Creator, deployment and cell.
The list is ordered by version ID. Each item contains only `id`, `version`,
`title`, `currency`, `amountMinor` and `environment`. Keep the supplied
DynamoDB condition private and check it together with current access before
returning any choices. It covers the same encrypted generation as the
list and also detects the first write to an uninitialized store. Restart
the authorized read if the generation changes.

An option is for display only. Eligibility, current payment connection
and file access need a fresh review when acting on a selection. The
DynamoDB Local check above exercises both a first insertion into an
empty deployment and a changed connection in an existing deployment.

Queue maintenance can also change this generation while leaving every
offer unchanged. Check the returned condition at the point of use even
when a previous list displays identical prices. The local comparison
covers a backlog alert, a repeated scheduler pass and a read of the
next eligible delivery. A write in another deployment on the same table
leaves this deployment's condition intact.

## Payment observations

With the `management` feature, call `Store::observations` with the worker
identity, a positive timeout below five minutes, the host clock and its
claim signer. Use the same deployment and key as member recovery.
Each call to `event` or `reconcile` leases at most one due delivery.
Use `Checks::AlreadyScheduled` after queue maintenance or
`Checks::Schedule` for a bounded standalone reconciliation pass.

The host supplies a read-only provider callback. Resolve the credential
from the supplied connection and restrict the read to the supplied verified
resource or stored checkout or payment. The payment integration exposes
`Lookup::checkout` and `Lookup::payment` for those stored records. Return
independent evidence and the provider status where applicable. Approval can
enqueue a separate capture job. No observation is permission to charge, send
a message or perform a provider write.

Completion checks the connection, source record and unexpired lease in the
transaction that records the outcome. A failed read can schedule a retry
only while that delivery is still owned. Start the next pass from the store
after an error, including after a lost response. Never replay an effect
from a stale in-memory copy.

After building the workspace, set `TEST_DYNAMODB_ENDPOINT` to a loopback
DynamoDB Local URL such as `http://127.0.0.1:8000` and run
`node adapters/aws/scripts/verify-commerce-observations.mjs`. The comparison
uses separate temporary tables and synthetic payment evidence. It also
checks connection rotation, lease loss, timeouts and invalid evidence.

## Checkout workers

The `management` feature also exposes separate order creation and capture
operations. Bind a store to one deployment and cell. Only invoke these
workers for authorized, previously accepted checkout jobs. Both operations
require a nonempty worker identity, a trusted clock and host eligibility
checks. Each provider call is bounded to 75 seconds.

- `Store::create_checkout_order` checks the current member, offer,
  merchant and lease before requesting an approval. Keep the same provider
  idempotency key on every attempt. The host supplies the transport.
  Completion binds the original connection and saves a pending order.
  An approval URL never proves payment. A retry beyond the queue's
  five-hour window requires review.
- Call `Store::capture_checkout` on a blocking worker with a live Tokio
  runtime and an implementation of `orders::CaptureProvider`. The
  provider reads the original order before capture. Recheck eligibility
  and the customer and connection before sending. An append-only
  `capture.request` audit reserves a single send. The provider must
  return independent settlement evidence. A lost response, conflict or
  expired lease cannot authorize a second capture. A retry can record
  observed payment evidence. An unresolved result remains unconfirmed.

Neither API returns a payment receipt to the consumer. Inspect the
committed checkout and delivery records for the outcome. A consumed turn
can also represent deferred or failed work.

Run `node adapters/aws/scripts/verify-commerce-order-workers.mjs` with
the same DynamoDB Local setup. It compares the original service's records
with the new workers, verifies the additional capture reservation, and
tests interrupted and competing attempts with a synthetic provider.
