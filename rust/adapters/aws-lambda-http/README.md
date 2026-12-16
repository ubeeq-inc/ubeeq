# Rust Lambda HTTP transport

Use `ubeeq_aws_lambda_http::run(handler)` for a sequential HTTP Lambda.
The handler receives `lambda_runtime::LambdaEvent<serde_json::Value>`
and returns a future yielding `Result<HttpResponse, lambda_runtime::Error>`.
It may borrow configuration that lives for the duration of the run loop.

Return `FunctionResponse::BufferedResponse` for a gateway JSON envelope
or `FunctionResponse::StreamingResponse` with a metadata prelude and a
`BodyStream` backed by a bounded receiver. Authorize each request before
opening its stream. The producer owns permission checks, accounting and
cleanup when the receiver goes away.

The adapter keeps invocation IDs, sends the HTTP integration prelude once
and separates it from the payload with eight zero bytes. A stream error
ends the body with sanitized [Lambda error trailers](https://docs.aws.amazon.com/lambda/latest/dg/runtimes-custom.html#runtimes-custom-response-streaming).
Previously sent bytes may already have reached the client. A failed
submission is never retried as a second response.

Run `cargo test --locked` here to exercise a child runtime against a
loopback HTTP server. The test requires no AWS credentials.

## Buffered API Gateway events

`gateway::Incoming::parse` accepts REST proxy events and HTTP payload
format 2.0. It yields an HTTP request with decoded bytes, the source
address when supplied, the reply format and the original event. Use the
original evidence when validating signed requests. The source address
and a supplied request ID are diagnostic fields only. Authenticate
before selecting a tenant, Creator or cell.

Use `gateway::invoke` to call an asynchronous HTTP service once per event.
Return `Reply::Text` or `Reply::Binary` around a byte response. An envelope
error does not call the service. Service errors propagate to the caller.
Never re-submit a mutating request just because writing a reply failed.

REST parameters keep repeated values in order and append a distinct
single value. Ordering across separate parameter names follows the input
map. HTTP events preserve the raw query string. Invalid base64, incorrect content lengths,
malformed headers, conflicting credentials and unsupported envelopes fail without
including the input in the error. Set application-specific limits before
parsing large bodies. This adapter accepts gateway string and null bodies.
It does not process load balancer events.

A router consuming JSON directly may use `gateway::route_event` to align
method and path aliases before dispatch. It preserves headers, body and
query fields. An explicit request path takes precedence. Unversioned
local events containing only a raw path are accepted. This helper does
not validate the envelope.

Call `incoming.version.respond` with the request method, an HTTP byte
response and the binary flag. Set the flag for media, even for valid
UTF-8. Non-UTF-8 bytes and compressed responses use base64 automatically.
The reply preserves repeated headers on REST and repeated cookies on
HTTP payloads. HEAD, informational, 204 and 304 replies carry no body.
No adapter error authorizes re-running an application operation.
