# Runtime contracts

Shared structured failures and plain JSON identities for native runtime
mechanisms. `identity::canonical_json` exposes the UTF-8 text used by
`identity::fingerprint` for byte-bounded records. It preserves ECMAScript
number spelling, UTF-16 property order and numeric-index enumeration. The
fingerprint remains the SHA-256 digest of that same text. `Error::to_json` preserves
the established `code`, `status`, `message` envelope, including null optional
fields. These exported types and encodings are compatibility contracts.

A fingerprint or failure envelope is not ownership, authorization, a current
policy decision or durable effect evidence. The host must obtain those facts
from its actual scoped stores, providers and accepting transactions. No product
policy, account addresses or operational credentials are defined here.
