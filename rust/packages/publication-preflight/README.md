# Publication preflight

`ubeeq-publication-preflight` implements the local review contracts from the public integrations package. A caller supplies the destination policy and the facts for one intended remote publication. The library needs no network, credentials, clock or Node process.

## Contracts

- `review(&Input, &Policy)` reports ordered issues for the content and for the current account. Configure allowed operations, media limits, disclosure precision and attestation requirements in the host. Pass the number of children in one publication as `itemCount`. Review independent Works separately.
- A mixed-disclosure warning by itself keeps the review unblocked. Without account facts, `admission.checked` is false even when `ok` is true. A review cannot authorize delivery. The worker must recheck account authority, destination, rights and safety holds with fresh trusted facts before a write.
- `fanvue::evaluate(Evidence)` returns the existing rights decision and ordered reason codes. The host must validate current evidence for the exact owner, Work and assets, including any required manifest, expiry and revocation. A reference alone never asserts ownership, age, consent or clearance. Do not pass a secret or manifest body to the evaluator.

Use whole, nonnegative, JavaScript-safe counts and byte limits. The reference review counts UTF-16 code units for captions, accepts exact and wildcard MIME patterns and uses en-US number grouping in messages. Only explicitly configured media capabilities count. Rust map lookups cannot inherit JavaScript object properties. Unknown connection and rights policy values fail decoding.

## Discord publication progress

Deserialize a trusted delivery snapshot as `discord::Journal` and call
`remaining` before offering to continue a multi-message publication.
The returned range excludes confirmed messages. A queued message with a
receipt, a gap in confirmation, an in-flight request, a conflicting channel
or an uncertain failure requires reconciliation. Keep the original journal
and the confirmed message IDs intact.

Supply the current destination with `discord::Target` before dispatch.
The journal check alone cannot verify access or authorize a request.
Recheck the actor, original destination binding, content and approval,
then claim the exact revision atomically. Only a definitive rejection
without a remote effect permits treating a failed message as unsent.
Never infer a rejection from a timeout or an incomplete response.

## Discord publication planning

Use `discord::planning::Channel::place` with host-verified channel facts.
A text channel can accept a new thread if creation is authorized. Supply
an existing thread ID only with the existing-thread layout. Verify the
parent, visibility and current permissions separately. A forum may require
a tag. Unknown tag availability still requires a fresh check before sending.

Use `planning::pack` to keep reviewed text blocks and attachments in order.
It accepts an introduction, ordered parts and a per-file byte limit.
Measure each actual upload after transformation. The planner uses a
1,900-character text budget, ten attachments and a 24 MiB combined upload
budget per message. These are local preparation limits. A host with tighter
limits should reject the plan before authorizing delivery. Preserve the
reviewed result with its source revisions and exact destination. Recheck
that evidence at dispatch. The planner performs no persistence or delivery.

## Local verification

Run `cargo test --locked --manifest-path rust/packages/publication-preflight/Cargo.toml`. After `npm ci` and `npm run build`, run `node scripts/verify-publication-preflight-rust.mjs` in an en-US locale to compare public TypeScript and Rust outputs with synthetic fixtures. The JSON stdin example is a test harness. It never accepts requests on a network socket.
