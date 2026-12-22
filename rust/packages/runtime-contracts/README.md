# Runtime contracts

Shared structured failures and plain JSON identities for native runtime
mechanisms. `identity::fingerprint` preserves ECMAScript number spelling, UTF-16
property order, numeric-index enumeration and SHA-256. `Error::to_json` preserves
the established `code`, `status`, `message` envelope, including null optional
fields. These exported types and encodings are compatibility contracts.

Use `identity::fingerprint_by` only for a contract that specifies a
different ordering for non-index keys. Its comparator applies recursively.
The default `fingerprint` contract and existing receipts keep UTF-16 order.

A fingerprint or failure envelope is not ownership, authorization, a current
policy decision or durable effect evidence. The host must obtain those facts
from its actual scoped stores, providers and accepting transactions. No product
policy, account addresses or operational credentials are defined here.
