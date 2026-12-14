# PayPal subscriptions

Use `Subscription::observe` with the checkout's original connection, plan
and reference. Only pass the returned value to `cancel` after persisting
the cancellation intent. The client disables automatic retries and redirects.
Treat an unknown result as requiring a fresh observation. Keep secrets and
provider responses out of logs. Tests use a loopback HTTP fixture.
