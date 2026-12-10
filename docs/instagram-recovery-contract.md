# Scoped Instagram recovery contract

Verifies an explicitly confirmed uncertain publication against a bounded owned-media
catalogue, then checks the remote ID, placement and captured caption digest. It does
not issue a new post or retry a remote write. Authorization/safety is checked before
provider reads and again before adoption. A host adapter must bind account credentials
and atomically enforce the publication revision or lease, current permissions,
idempotency and audit evidence. An ambiguous commit propagates for reconciliation.

This unpublished replacement contract has offline fixtures only. Durable adapters,
Rust endpoint parity and provider qualification are outstanding. It must remain draft
and disabled until those companion changes are reviewed. Product UI, consent wording,
credential custody and deployment policy belong downstream. No private compatibility
pins are changed by this public package addition.

A Rust library counterpart now lives at `rust/integrations/instagram-recovery`. The parity command
executes the production TypeScript and Rust functions against the same JSON
fixtures, comparing returned values, errors and every host-port call. This verifies
library semantics only. Durable Local/DynamoDB adapters and application HTTP/worker
wiring remain unqualified; do not enable or delete backend endpoints on this basis.
