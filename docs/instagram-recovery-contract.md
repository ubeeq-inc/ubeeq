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
