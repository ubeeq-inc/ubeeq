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
