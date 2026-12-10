# Runtime contracts

Shared structured failures and plain JSON identities for native runtime
mechanisms. `identity::fingerprint` preserves ECMAScript number spelling, UTF-16
property order, numeric-index enumeration and SHA-256. `Error::to_json` preserves
the established `code`, `status`, `message` envelope, including null optional
fields. These exported types and encodings are compatibility contracts.

A fingerprint or failure envelope is not ownership, authorization, a current
policy decision or durable effect evidence. The host must obtain those facts
from its actual scoped stores, providers and accepting transactions. No product
policy, account addresses or operational credentials are defined here.
