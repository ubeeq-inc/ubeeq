# WordPress REST observations in Rust

This crate implements the local contract from
[`wordpress-contracts.ts`](../../../packages/integrations/src/wordpress-contracts.ts).
It has no HTTP client, resolver, token storage or job runner.

- `capabilities` combines the authenticated user's declared rights with
  top-level and per-endpoint methods. A reported capability is a hint for
  a client. Recheck permissions before every effect.
- `post_snapshot` projects a REST post or page into the editable wire
  representation. Raw text takes precedence even when empty. Keep the
  category and tag order, repetitions and optional integer identifiers.
- `differences` compares two outputs of `post_snapshot` in contract order.
  Missing authors and featured images remain absent on the relevant
  side of a change. A diff grants no permission to overwrite a newer edit.

## Validating an installation host

`site::SiteHost::parse` requires a standard HTTPS authority without
credentials. It converts a DNS name to its ASCII form and strips one
root dot so an operator can compare the resulting name against a
similarly normalized site policy. It rejects single-label and local names.
A literal address must pass the same address checks as a DNS answer.

For a name, supply **all** current A and AAAA answers to `check_answers`.
An empty set or any disallowed answer rejects the entire set. For a
literal, supply only that literal. The filter conservatively excludes
special allocations described by the
[IANA IPv4 registry](https://www.iana.org/assignments/iana-ipv4-special-registry/iana-ipv4-special-registry.xhtml)
and [IANA IPv6 registry](https://www.iana.org/assignments/iana-ipv6-special-registry/iana-ipv6-special-registry.xhtml),
including documentation and transition ranges. IPv6 is limited to the
ordinary global unicast allocation within `2000::/3`.

The caller must still apply network and host policy, use bounded resolution
and bind any actual connection to the checked addresses while preserving
the DNS name for TLS verification. Resolve and validate again before each
request and each redirect. Never forward credentials across origins.
Keep stricter network policy where a locally routed address uses public
number space. Validation does not prove reachability or site ownership.

## Local verification

Run from the repository root with the integration package built and the
locked Cargo dependencies cached.

```sh
cargo test --locked --offline --manifest-path rust/integrations/wordpress/Cargo.toml
node scripts/verify-wordpress-contracts-rust.mjs
```

The comparison uses 320 synthetic combinations. The address tests supply
literal fixtures and make no DNS or provider requests.
