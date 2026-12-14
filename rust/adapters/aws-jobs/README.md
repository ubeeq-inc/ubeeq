# DynamoDB JSON job queue

A fixed-client/table SDK store for `ubeeq-durable-jobs`, using the original
`durableJobs#<id>` / `record` envelope and original full job values. No alternate
compact schema or financial records are introduced. It preserves the original
repository index pagination, accepting revision/claim/lease conditions and exact
JSON attribute budgeting. Binary/set payloads outside this JSON profile are not
converted to invented JSON envelopes. Unsupported original evidence fails closed.

Construction binds operational resources only. It proves no account ownership,
Creator role, source access, native runtime readiness or permission to publish.
The caller must supply an actual owned host client; wakeup transports are injected.

A captured lease can form a native transaction condition only through the exact
same `DynamoJobs` object. A second store with identical addresses is rejected.
The condition retains the actual current revision and complete original job.
The host must combine this with its own current actor/source/safety/financial
conditions in one same-client accepting transaction, and poison that transaction
if enlistment fails. Returning a condition is not configured-host qualification.

`AwsWakeups` supplies actual SQS and optional EventBridge clients. It sends the
original ordered detail bytes to SQS first, then the event bus; errors propagate
without compensating the already-durable job. SDK retry settings and credentials
come from the trusted shared configuration. Loopback tests exercise real clients
and the same request ordering, not live queues or personal credentials.

## Cross-language dispatch test

After the workspace build and a locked Cargo fetch, set
`TEST_DYNAMODB_ENDPOINT` to a disposable DynamoDB Local listener on
`http://127.0.0.1:PORT`. Run `node adapters/aws/test/worker-dispatch.rust.mjs`
from the repository root. The script creates and removes a unique local
table, enqueues records with the Node adapter, invokes the Rust dispatcher
and reads the results back through Node. It checks the current lease
condition against DynamoDB, retry identity, request correlation, build
completion, replay and foreign-cell isolation. Website execution and
notifications use fixtures. No hosting provider is called.
