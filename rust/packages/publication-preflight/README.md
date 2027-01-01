# Publication preflight

`ubeeq-publication-preflight` implements the local review contracts from the public integrations package. A caller supplies the destination policy and the facts for one intended remote publication. The library needs no network, credentials, clock or Node process.

## Contracts

- `review(&Input, &Policy)` reports ordered issues for the content and for the current account. Configure allowed operations, media limits, disclosure precision and attestation requirements in the host. Pass the number of children in one publication as `itemCount`. Review independent Works separately.
- A mixed-disclosure warning by itself keeps the review unblocked. Without account facts, `admission.checked` is false even when `ok` is true. A review cannot authorize delivery. The worker must recheck account authority, destination, rights and safety holds with fresh trusted facts before a write.
- `fanvue::evaluate(Evidence)` returns the existing rights decision and ordered reason codes. The host must validate current evidence for the exact owner, Work and assets, including any required manifest, expiry and revocation. A reference alone never asserts ownership, age, consent or clearance. Do not pass a secret or manifest body to the evaluator.

Use whole, nonnegative, JavaScript-safe counts and byte limits. The reference review counts UTF-16 code units for captions, accepts exact and wildcard MIME patterns and uses en-US number grouping in messages. Only explicitly configured media capabilities count. Rust map lookups cannot inherit JavaScript object properties. Unknown connection and rights policy values fail decoding.

## Local verification

Run `cargo test --locked --manifest-path rust/packages/publication-preflight/Cargo.toml`. After `npm ci` and `npm run build`, run `node scripts/verify-publication-preflight-rust.mjs` in an en-US locale to compare public TypeScript and Rust outputs with synthetic fixtures. The JSON stdin example is a test harness. It never accepts requests on a network socket.
