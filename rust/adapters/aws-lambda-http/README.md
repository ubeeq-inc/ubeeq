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
