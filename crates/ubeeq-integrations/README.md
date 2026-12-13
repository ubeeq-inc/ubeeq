# Rust integration foundation

Product-neutral integration contracts and HTTP primitives. This crate is unpublished;
adding an adapter does not enable it in a deployed application.

The default transport permits HTTPS public targets only, validates literal addresses
and DNS answers at connection time, rejects mixed public/private answers, disables
redirects and proxies, bounds body reads before copying, and applies a 30-second
request deadline (5-second connect deadline). Hosts may choose a deadline up to
120 seconds. Hosts that intentionally support a private service must construct a
separate `for_self_hosted` transport bound to one exact origin; request input cannot
select this exception. Network egress controls should enforce the same host policy.

A write that loses its response, exceeds response bounds, times out after connection,
or returns an uncertain server error yields `AmbiguousSubmission`. Reconcile against
remote evidence before retrying. The transport does not make remote effects
idempotent or store authoritative receipts; the host must supply durable operation
ownership, idempotency, and append-only evidence.

Contract tests use deterministic mock responses or loopback fixture servers. They
never contact providers, require credentials or incur provider charges.

```sh
cargo +1.100.0 fmt --manifest-path crates/ubeeq-integrations/Cargo.toml --check
cargo +1.100.0 clippy --locked --offline --manifest-path crates/ubeeq-integrations/Cargo.toml --all-targets -- -D warnings
cargo +1.100.0 test --locked --offline --manifest-path crates/ubeeq-integrations/Cargo.toml
```

The adapter batches preserved from #370 remain draft until their API contracts,
authorization boundaries, pagination, webhooks, and uncertain write behavior have
been reviewed individually. Passing mock tests is not provider qualification.
