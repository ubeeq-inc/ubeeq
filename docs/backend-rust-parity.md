# Backend Rust parity and Node retirement

A Rust binary, unit-test count, health response, or configuration-denial response
is not evidence that the application's Node behavior has been replaced. Inventory
all exported Lambda entry points and selected shared handler factories in
`migration/backend-parity.json`. Hash backend sources and compatibility inputs so
changes invalidate prior qualification. Keep frontend, build and local tooling
requirements separate from Lambda runtime readiness.

`node scripts/backend-parity.mjs` checks inventory completeness and the integrity
of evidence. `--require-parity` fails while any backend entry remains blocked.
A `local-parity` entry requires a command that executes both implementations on the
same fixtures, hashes of those fixtures and Rust production sources, and explicit
coverage of success, invalid input, authorization, replay, partial failures and
ambiguous outcomes. Inapplicable behavior requires an explanation. The inventory
check does not execute those commands; CI must run them independently.

The retained entry baseline also detects a source export deleted together with its
current inventory row; retiring that baseline is an explicit reviewed change.
The guard deliberately rejects removal of an inventoried Node export even after
local parity. Retirement is a subsequent reviewed change: verify the application
routes, durable stores, worker triggers and packaged bootstrap before deleting the
old entry and recording its replacement. A strict all-backend check is a readiness
report, not an instruction to deploy. Deployment remains a separate explicit action.

Private consumers may pin this verification tool independently from their runtime
library pins. Such a tool pin must identify an exact reviewed source commit. No
private application pins are changed from this public repository.

## Customer scope claims

Build the workspace with `npm ci` and `npm run build`. Run
`cargo test --locked --manifest-path deployments/aws-serverless/customer-scope-claims/rust/Cargo.toml`
to cache the locked dependencies, then run both comparisons from the root.

- `node scripts/verify-customer-scope-rust-parity.mjs` compares the source
  factory with the Rust scope functions.
- `node scripts/verify-customer-scope-lambda-parity.mjs` imports the compiled
  AWS package and invokes the actual Node trigger and Rust bootstrap. A local
  Runtime API delivers synthetic events. A second loopback endpoint records
  signed delegate invocations, including their region, invocation type and
  payload. The fixtures cover warm replay, rejected realms, versioned ARNs,
  malformed replies and an interrupted connection after receipt.

Both additional fixture lists pin the shared event file by SHA-256. Review
changes to the shared events before refreshing those pins. These tests use
synthetic credentials and require no AWS account. Deployment and removal of
the Node comparison sources remain separate decisions.

Both triggers make one synchronous delegate attempt per invocation. This
disables SDK retries, including retries for transient service failures.
If a reply is lost, the trigger rejects the token request. The delegate
may already have run. A new request from Cognito can invoke it again, so
delegates must still tolerate replay.

## Reference web

After the workspace build, run
`cargo test --locked --manifest-path deployments/aws-serverless/reference-web-rust/Cargo.toml`
and `node scripts/verify-reference-web-rust-parity.mjs`. The comparison packages
the current assets in a temporary directory and serves the same requests
through the HTTP handler, compiled Function URL bridge and Rust bootstrap.
A loopback upstream checks the path, query, body and permitted headers. It
also simulates a redirect, denial, truncated response and lost write reply.

The comparison uses HTTP semantics for HEAD, ignores transport-generated
headers, applies the bridge's default cache policy to direct HTTP responses
and compares JSON structurally. Binary and text responses are compared by
digest. The Rust bootstrap must return an empty body for HEAD. These checks
exercise local behavior. They do not establish AWS payload limits, routing
or permissions in a deployed environment.

## Migration operator API

Build the workspace and fetch the locked dependencies for
`deployments/aws-serverless/migration-control-rust/Cargo.toml`. Set
`TEST_DYNAMODB_ENDPOINT` to the HTTP address of DynamoDB Local on 127.0.0.1
with an explicit port. Run `node scripts/verify-migration-operator-rust-parity.mjs`.
The driver creates a disposable synthetic table and a loopback SQS receiver.
It compares the compiled operator entry point with the Rust bootstrap,
including IAM partition checks, cell redaction, cursor continuation, a
corrupt page and the exact command delivered to the queue.

An operator command now makes a single SDK send attempt. If the reply is
lost, a 500 response leaves delivery unknown. Check the migration checkpoint
before resubmitting. A repeated operator request or SQS delivery can still
produce duplicate work. The worker must enforce the checkpoint transition.
The API keeps internal queue diagnostics out of error responses. Commands
require an object body when supplied, and cursors belong to one collection.

## Migration control worker

Use the same DynamoDB Local endpoint as the operator API. After fetching
locked dependencies and building the workspace, run
`node scripts/verify-migration-worker-rust-parity.mjs`. It builds the Rust
worker with the worker feature, runs both queue handlers against a synthetic
table, and captures signed regional Lambda and S3 traffic on loopback.

The comparison checks batch failures, the order of cell commands,
checkpoint writes, route revisions, rollback windows and object bytes.
It normalizes generated timestamps after checking them. Node uses one SDK
attempt in the fixture so a lost cell response reaches the queue handler.
Rust enforces one synchronous invocation attempt in the worker. A failed
record is eligible for redelivery, so each cell must tolerate replay.

Additional Rust cases exercise registry drift, changed routes, missing
verification evidence, conflicting destination ownership and recovery after
a lost upload acknowledgement. The local receiver cannot qualify live AWS
permissions, SQS delivery timing or the regional cell implementation.

## Regional migration cell

With the worker prerequisites above, run
`node scripts/verify-migration-cell-rust-parity.mjs` against DynamoDB Local.
The comparison invokes both cell handlers across source and destination tables
for all seven operations. It verifies export bytes and portable checksums before
comparing manifests without generated timestamps and digests. It exercises
partial import recovery, lost enable replies and retirement replay.

Rust also checks the live cutover route before retirement, retains financial
evidence and the source hold, and recovers an export after a lost S3 response.
Sorting JSON object keys stabilizes the stored bytes across fresh processes.
Existing objects with different bytes remain protected from overwrite.
This fixture uses a synthetic manifest transfer with no media objects.
Live storage, IAM and deployment qualification remain separate.

## Reference processing worker

Run `node scripts/verify-reference-worker-rust-parity.mjs` with the migration
suite prerequisites and OpenSSL. The Node upload adapter requires HTTPS.
The fixture generates an ephemeral loopback certificate, trusts it in a
child process and discards the files afterward.

The comparison covers the default unmetered AWS reference host. It checks
durable job transitions, creator and cell ownership, output plans, object
versions, moderation evidence, audit counts, processing reservations and
settlements for units and bytes. The physical receipt commits independently
of asset publication. Losing the final lease after the copy preserves the
storage charge and settles the failed processing attempt at zero units.
An external quota integration would need its own delivery acknowledgement.

The Rust worker targets the notified job and rejects foreign notifications.
The Node worker polls for any eligible job in its own cell. Rust acknowledges
a durably dead-lettered job immediately. Node reports that record as failed
once more. The fixture checks these distinctions explicitly. Additional Rust
cases cover recovery after a retry, invalid batches, scheduled notification
repair and lease loss. These local checks do not qualify live AWS resources
or custom processing and quota adapters.

## Reference API

With the same local dependencies, run
`node scripts/verify-reference-api-rust-parity.mjs`. The authenticated
comparison uses a test build of the Rust Lambda with synthetic signing
keys and a loopback identity provider. It exercises token verification,
account binding, creator and work mutations, collections, metadata
import and export, uploads and failure recovery. It checks response bodies,
headers, idempotency, queue notifications and durable storage settlements.
A separate run exercises public routes on the ordinary Rust executable.
Only the test build accepts the fixture identity settings.

The default reference Lambda returns 404 for the entire operations
namespace. A host can explicitly opt in to the Rust instance operator
routes with `UBEEQ_REFERENCE_INSTANCE_OPERATOR_API_ENABLED=true`. A verified
creator session and the current persisted instance operator claim are
still required. Setting up a creator alone leaves these routes disabled.
This does not affect the separate IAM migration operator endpoint.

The local comparison allows differences in transaction boundaries and retry timing. Rust commits
imported records and the completed checkpoint atomically, so a new
checkpoint has revision 1 where the prior three-step process reached 3.
After an uncertain queue acknowledgement Rust can reoffer the same
durable job ID. Replay must preserve the original asset, storage usage
receipt and job identity. Replaying initiation or completion on a sealed or retained upload
returns its specific recovery error. An unfinished upload without accounting
evidence requires reconciliation before either operation. These rejected
requests preserve the stored record and enqueue no work.

Both reference workers close expired, never-issued uploads and preserve the
closure proof across retries. The unmetered Rust host commits the seal and
closed reservation receipt in one transaction. The revision check prevents
concurrent issuance. A previously issued URL requires storage reconciliation
even after expiry.

## Issued upload recovery

A retry of upload initiation and the recovery worker both reconcile expired
issued URLs. They first record the closing state under a revision check.
A missing object triggers a conditional empty PUT. Only a verified, versioned
marker at the issued key proves closure. The marker stays in place to reject
late writes. An uncertain PUT response requires another storage read.
An inaccessible object or conflicting marker leaves the reservation open.

A valid original produces a storage receipt even if the work disappeared.
A writable work gets the asset, moderation evidence, audit record and a
durable processing intent. The shared fixture checks one completed job and
the same job ID after replay. The Node queue acknowledgement can arrive on
the next pass. Rust records it on the first successful notification.
A conflicting completion or missing work leaves the original retained for
reconciliation. The local storage double exercises a write racing the marker,
a lost marker response and a temporary access failure.

The local inventory does not qualify external identity, live storage,
downstream applications or deployment packages.
Keep Node retirement and deployment gated on those separate reviews.
