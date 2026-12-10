# Durable credit reservations

Reusable Rust orchestration for scoped, multi-lot credit reservations and partial
settlements. `Ledger` supplies validated current records, policy-defined lot
ordering, immutable evidence and atomic provider transactions. `Limits` captures
the host's bounded transaction profile. This crate has no pricing, grant-source,
entitlement, branded policy or deployment configuration.

`reserve` preserves request/allocation fingerprints, oldest-expiring allocation,
replay and conditional-conflict readback. `settle` commits consumed credits,
releases the unused remainder, and accepts measured byte events and same-write
external effects. Accepted events, lot versions and reservation state remain in
one transaction. Non-conditional unknown outcomes remain errors for caller
reconciliation; they do not imply an absent financial effect.

A plan one item above its configured limit may preclaim one immutable identity.
The identity is metadata only. Its actual event, all financial mutations and
accepting conditions remain in the final atomic write. Reserve identity birth
requires current admission guards and financial-receipt absence; its event
namespace also binds the complete transition/effect plan. Settlement identity
birth requires the original RESERVED financial receipt. Ledger implementations
must construct private, same-ledger witnesses only from exact permanent receipt
readback. A pending identity never establishes accepted usage or a reservation.

Persisted JSON field names and hashes match the existing reservation protocol.
Canonical hashes use ECMAScript binary64 formatting and UTF-16/object-index key
ordering. JSON inputs use Rust `serde_json::Value`; host adapters are responsible
for their complete external argument and string contracts. This crate alone does
not qualify any configured API, quota policy, worker or application.

The companion `ubeeq-aws-credit` implements the PK/SK DynamoDB protocol. A private
consumer must explicitly pin both crates, retain its business policy, and qualify
the genuine Node/Rust runtime with its own locked dependencies. No consumer pin
is updated by this public change. No package publication is configured.

Coordinator API work in this branch adds optional `Error::service_code` metadata
so an outer quota coordinator can distinguish a transaction-conflict retry from
the credit engine's established conditional replay. `invalid` and `conflict`
constructors retain `None`; direct struct literals need the new field. Current
Rust consumers must explicitly update their source pin and requalify; no persisted
format or Node export changes. `Reservations::ledger` borrows the same bound
ledger for coupled byte-event evidence and cannot create an identity witness.
