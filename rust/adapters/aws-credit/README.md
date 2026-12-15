# DynamoDB credit ledger

`AwsLedger<P>` binds an actual SDK client, PK/SK table and injected `Policy` to
`ubeeq-credit-reservations`. The host owns complete lot/event validation and
allocation tie ordering, including source classes and expiration policy.
Construction does not prove account, tenant, Creator, cell or table ownership.
The application must establish that authority before supplying this ledger.

Reads use strongly consistent primary queries and preserve the full original lot,
reservation and event records. Reservation readback verifies immutable grant
identities, safe counters, allocation hashes, all reserve/commit/release events,
and the identity plus actual event for recorded byte usage. Pagination rejects
repeated physical keys and cursors. Existing schema-1 reservations and full/release
settlement hash shapes are retained; partial consumption adds only the established
optional fields.

Lot transitions keep an immutable UPDATE identity, EVENT and version/identity CAS.
A partial commit/release pair shares one physical lot CAS without inventing an
intermediate committed version. Additional effects target other tables and join
the same transaction. SDK retries use the supplied client's configuration;
conditional cancellation is distinguished from unknown outcomes.

Maximum-size plans use private `PendingIdentity` witnesses. The adapter reads the
complete actual receipt after successful, conditional or unknown replies. An
extra TTL or unknown physical field requires reconciliation. The witness cannot
be deserialized or reconstructed, and another ledger cannot use it even with the
same client/table. Every actual event and counter/financial write still belongs
to the final transaction. Point-read conditions on the same item are combined
with independent placeholders so none of the original guards are dropped.

Tests use synthetic credentials and loopback SDK responses only. Full application
qualification additionally requires actual durable-store comparisons in the
consumer, current authorization, quota policy, routes and packaged handler tests.

## Mixed byte and credit quota

`quota::Quota<C, P, N>` binds the same actual regional client and credit ledger to
an independent usage table. `C` validates the host's complete financial records;
`P` supplies current server-owned policy, original conditional authority guards,
historical delivery selection and locale-aware inventory ordering. `N` is a
trusted clock. The required `P::removal_lot_blockers` callback keeps grant-source
and purchased-credit resolution choices in the host. This public crate defines
no product or provider source classes. Policy and configuration are operational
inputs, not proof of account, tenant, Creator, cell, entitlement or home ownership.

Reservations couple original multi-lot credit effects with storage and delivery
counters in the same transaction. Settlement preserves partial consumption,
measured delivery periods, negative storage observations and exact replay after
admission ends. Storage-only and never-issued closures have their own immutable
receipts. Owned-byte removal requires the complete original storage-only settled
receipt and positive byte evidence, then writes an immutable linked negative
observation; it does not refund processing credits or erase historical usage.
Capacity initialization requires authoritative baseline identity and actual byte
ledger reconciliation. Inspection and migration reconciliation never reset or
reseed existing counters.

Creator removal retains complete quota, credit, lot and permanent cancellation
inventories. A successful guard transaction precedes each private
`RemovalCapture`. `PreparedRemoval` and `RemovalPin` retain the adapter identity,
original Creator birth/home, token hash and generation. These native types have
no public constructors or deserializers. `observation()` is informational JSON and
cannot be submitted as accepting evidence. A stale or foreign capture cannot
finalize a removal. Finalization requires no remaining financial blockers;
release creates permanent same-operation cancellation. Unknown accepting replies
require inspection/retry under the original durable evidence. Cancellation never
releases another operation or a finalized fence, and creates no balance history.
Archived finalization can be inspected using its saved financial scope when live
policy is gone.

Incoming financial writers borrow `financial_binding().ledger()` and retain
**all** `financial_routing` conditions in their final transaction, alongside their
own owner/payment authority. Routing observes the old admission revision before
resolving policy, so a concurrent pin cannot turn an old grant into a newly
admitted one. `require_financial_ledger` rejects another quota adapter's binding
even with identical client/table addresses. Reading a route or borrowing a ledger
is not permission to grant, spend, delete a Creator or publish content.

Persisted quota/capacity/baseline schema 2 and closure/removal/control schema 1
formats are unchanged. Complete records, original hashes, unknown fields and
append-only evidence are retained. The core error's optional service class lets
quota retry `TransactionConflictException` while preserving credit-only
conditional/readback behavior. Consumers constructing core `Error` with struct
literals must supply the new field; constructor-based consumers need no change.
No downstream compatibility pin is changed here.

Local development compares actual Node and Rust SDK writes against disposable
DynamoDB Local tables. This is component evidence. Linux consumer qualification,
complete failure/race/max-transaction/paging coverage, configured factories and
real downstream handlers are still required before application parity or Node
removal can be claimed. No availability or deployment capability is upgraded.

SDK read failures retain their service class as well as the existing opaque SDK
message. They never set the accepting-write conflict flag: a failed observation
cannot establish a successful conditional transition or justify replay evidence.
Quota can use the original service classes to restart a bounded fresh observation;
credit-only accepting conflict/readback rules remain unchanged.

## Conditional writes after quota checks

Use `Quota::capture_current_admission` when accepting a durable change against
an existing reservation. Use `capture_current_policy` only for operations
that already have independent authority for the physical effect. A policy
check alone never proves a charge, reservation, or permission to read data.

Both functions expose the existing response through `CheckedAdmission::decision`.
A successful call also gives the host a single set of DynamoDB condition
checks through `into_conditions()`. Denial yields `None`. The caller must
include **every** condition in the accepting transaction on the same
regional client. This includes the removal control and original policy
revision checks. Preserve source ownership, current actor, file, and time
constraints as additional host checks.

When two authorities protect a single DynamoDB item, identical conditions
may be included once. Otherwise conjoin them with distinct placeholders or
refuse the operation. Never drop one to fit the transaction size limit.
Reopen authority after contention or expiry. Reconcile an ambiguous write
before retrying. These checks are request-local and contain table addresses
and authority data. Do not serialize them to clients or persist them in jobs.

The original `check_current_admission` and `check_current_policy` methods
retain their return values and retry behavior. This addition requires no
change to persisted records, access grants or the existing quota tables.
