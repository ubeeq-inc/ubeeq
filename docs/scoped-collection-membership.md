# Scoped additive membership contract

This unpublished public primitive replaces the unsafe read/replace approach found
in a downstream collection-management proposal. A revision conflict causes a fresh read and additive union. Other
write errors are ambiguous and propagate for durable reconciliation. There is no
process-local lock or authoritative in-memory state.

The host adapter must atomically validate tenant, Creator, cell, actor permissions,
expected revision, operation idempotency and membership changes, together with audit
evidence. Implementing compareAndSwap as a read followed by an unconditional replace
violates this contract. Authorization is checked before each read and again by the
commit adapter. The operation does not remove existing memberships.

Product access policy and shared branded selection UX belong in private libraries. This
module knows only collection and member identifiers. Downstream adapter wiring and
Rust endpoint parity must be reviewed before enabling the feature. No compatibility
pin changes are made from this public PR. The unconditional read/replace implementation must not be enabled.

A Rust library counterpart now lives at `rust/contracts/collection-membership`. The parity command
executes the production TypeScript and Rust functions against the same JSON
fixtures, comparing returned values, errors and every host-port call. This verifies
library semantics only. Durable Local/DynamoDB adapters and application HTTP/worker
wiring remain unqualified; do not enable or delete backend endpoints on this basis.
