# AWS inference transport

`ubeeq-aws-inference` supplies a real Bedrock Converse SDK transport and an
explicit accepted-request lifetime. Credentials, endpoint/region, model routing,
prompts, tool definitions, current authorization, request budgets and durable
attempt/accounting records belong to the host. This crate defines no application
policy and does not deploy an inference service.

Construct `Converse::owned` with trusted service configuration to force exactly
one SDK attempt. `Converse::shared` retains a caller-owned SDK client, including
its retry and transport configuration. A correlation key is not a provider
idempotency guarantee; unknown outcomes require the host's durable recovery path.

`send` synchronously accepts the call and starts its actual SDK operation on the
current Tokio runtime. The caller must record any required durable attempt before
calling it. Dropping the result waiter does not abort the accepted operation.
`close` closes admission immediately and returns a future that drains the original
accepted calls, retaining their original result/error and explicit deadline. The
host must drain before stopping the Tokio runtime. Closing a shared adapter drops
its clone; its owner's original SDK client remains usable.

`send_with_interceptors` supports real per-call SDK interceptors. Application
compatibility choices belong in the host. `send_observed` additionally retains an
actual buffered wire response for a host qualifying a previous decoder contract.
It always executes the generated Rust SDK deserializer: a decoder failure remains
an error with wire evidence, never a fabricated successful `ConverseOutput`.
Response debug output includes only status and byte length. Hosts remain
responsible for handling response and error content as potentially sensitive.

`node_wire::binary_fields_valid` preserves the retained official JavaScript
SDK's base64 boundary when a host qualifies that decoder contract. Its nine
public AWS response paths come from the ConverseResponse schema in
`@aws-sdk/client-bedrock-runtime` 3.1167.0. The helper checks declared binary
fields even when application policy ignores them, while arbitrary JSON tool
input remains document data. It does not normalize a complete response, validate
an application's tool schema, or reinterpret SDK errors as SDK successes.

The crate is initially consumed through explicit Git revisions (`publish =
false`). Its direct Bedrock SDK version is pinned to 1.151.0. Review a consumer's
full lockfile before adoption; adding this adapter must not silently upgrade its
existing registry cohort. Complete configured applications and downstream
handlers require their own qualification.

Tests use synthetic credentials and literal loopback HTTP endpoints with the real
SDK. They cover signing, owned retry suppression, deadline/unknown outcomes,
immediate admission closure, accepted-call draining, a dropped waiter, preserved
caller ownership and retained wire evidence after actual SDK decode failure.

```sh
cargo +1.100.0 test --locked --manifest-path rust/adapters/aws-inference/Cargo.toml
cargo +1.100.0 clippy --locked --all-targets --manifest-path rust/adapters/aws-inference/Cargo.toml -- -D warnings
```
