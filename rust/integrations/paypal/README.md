# PayPal subscriptions

Use `Subscription::observe` with the checkout's original connection, plan
and reference. Only pass the returned value to `cancel` after persisting
the cancellation intent. The client disables automatic retries and redirects.
Treat an unknown result as requiring a fresh observation. Keep secrets and
provider responses out of logs. Tests use a loopback HTTP fixture.

## One-time captures

Build `capture::Checkout` from the scoped checkout and its original merchant
connection. The worker must exclude recurring billing. Call `observe`
first. Existing captures are read independently, including on replay.
Only consume an approved observation after committing the request intent.
The adapter sends the persisted request ID and reads the order again even
if the POST fails. A missing or inconsistent result must never grant access.
Reconcile unknown outcomes by observation alone.

The tests require the built Node integration and commerce packages. They
compare normalized evidence with the Node adapter using a synthetic fetch
implementation and exercise HTTP behavior on loopback.

### Incoming notifications

Pass the original body and a case-insensitive, single-value header reader
to `webhook::verify`. Use the stored environment, client and webhook ID.
Only the fixed verification endpoint receives the certificate URL.
On success, pass the returned payload to the commerce inbox inside a
transaction that rechecks the connection. Never acknowledge a storage
failure or use the event itself as evidence of a completed payment.

### Event evidence

Use `capture::events::reconcile` with the verified event resource and
the merchant from the original connection. Capture, refund and dispute
lookups require independent order and payee checks. Subscription reads
cover up to 400 days in windows of at most 179 days. Incomplete pages
and contradictory overlapping transactions fail reconciliation. These
lookups never send capture or subscription changes.

`capture::events::recheck` reads a stored capture, order or subscription with
an expected merchant. Only verified one-time event processing may discover
an unbound merchant from a provider order. Subscription reads require a
bound merchant. No lookup issues a payment mutation.

`capture::creation::create` creates one-time orders and monthly or annual
subscriptions from a persisted reference. It verifies order amounts, plan
terms and subscription identity with independent reads. An unidentified
subscription seller requires an uncaptured verification order. Each step
reuses its original request ID. The caller must enforce the retry window
and validate the approval URL before publication.

### Webhook registration

Use registration::Registration with a deployment-configured HTTPS callback.
Supply a lease check before each mutation. After an ambiguous create, repeat
ensure to discover an existing exact callback. Duplicate matches require review.
Removal leaves other callback URLs untouched. Keep credentials and access tokens
out of logs and public responses.
