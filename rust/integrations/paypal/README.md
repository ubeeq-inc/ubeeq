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
