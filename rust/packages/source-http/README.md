# Private source file HTTP routes

This library implements the retained Studio file contract. A host supplies
verified sessions, current repository authority, storage and quota adapters.
It has no listener, runtime JavaScript dependency or deployment configuration.

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/studio/files` | List accessible files, optionally scoped by `creatorId` |
| POST | `/studio/files/uploads` | Stage an audited source, then reserve and issue an upload |
| POST | `/studio/files/{id}/upload-url` | Resume only the same pending file |
| PUT | `/studio/files/{id}/local-upload` | Consume a bounded, checksum-checked binary upload |
| POST | `/studio/files/{id}/complete` | Recover a receipt and report validated readiness |
| POST | `/studio/files/{id}/cancel` | Check the current revision and seal or retain bytes |
| GET | `/studio/files/{id}/download` | Read or authorize attachment delivery of one exact version |

All paths also accept the `/api` prefix. The five per-file actions allow a
trailing slash. Send the original escaped path and the first decoded Creator
query value. A route miss returns `None` without consuming credentials or the
body. Responses use private, no-store caching and disable content sniffing.
Keep signed URLs, raw journals, payloads and session data out of diagnostics.

## Binding requirements

- Resolve the actor and home from the trusted request. Recheck the active
  account, tenant, Creator membership and safety policy for each operation.
  Only the host can supply the scoped storage bucket. Include current file,
  journal and Work evidence in the read guard. Fail closed on ambiguous
  lookups. Preserve unknown host file fields, including on replay.
- Commit file creation and its audit atomically before any quota or provider
  operation. The host must check current authority and source absence at
  commit. A client retry uses the original file ID and upload-url route.
  Follow the source-uploads contracts for quota, fencing and settlement.
- Deliver bounded chunks to the incoming adapter. It must release unread
  input on drop. Consume `CheckedBody` through EOF using a conditional private
  write. A length or checksum failure withholds the final chunk. Do not
  resubmit an uncertain write. Disconnect or abort the transport on any
  stream verification failure after response headers have been sent.
- The host must authorize the storage origin and bind the exact object,
  version, Creator and cell before signing. Downloads use a verified stream
  or a private HTTPS attachment link lasting at most 60 seconds. Direct
  uploads require a single part. A location outside the owned key format
  stays untouched and requires a separate legacy driver.
- Run authentication before reading request bytes. The reference server
  rejects a customer at its session boundary with a generic access error.
  A host that supplies a verified customer session to the handler instead
  receives the explicit Creator denial. Neither path authorizes a read.

## Upload denials

The additive `source-uploads` entry point `admission::initiate_detailed`
preserves the stage of a definite refusal. This keeps the quota and current
admission messages distinct when the host uses a single reason code for both.
The original `admission::initiate` API keeps its existing return type and
behavior. A retry after a metadata conflict also checks the current completion
policy. Denial leaves the physical receipt available for authorized recovery.

## Local verification

After the workspace build, run `cargo test --locked --manifest-path
rust/packages/source-http/Cargo.toml` and
`node scripts/verify-retained-source-http-rust.mjs`. Fetch the locked Rust
dependencies first if needed. The comparison drives the real Node server
against local SQLite and a private temporary directory. The Rust example
models transactions, signed offers and stored versions in a test process.
It exercises the actual HTTP, upload and storage libraries. Product hosts
still need independent repository, transport and packaging qualification.

## Joining a private draft transaction

Use `Stage::prepare` with the server's stable file identifier, current verified
actor, trusted scope and authorized Work from the same snapshot as the draft.
The model callback may add host fields. Validate storage availability before
staging. The result contains pending metadata and an append-only audit. Commit
both with the draft, command receipt, access checks, Work revision, and file
and upload journal absence conditions. A losing writer must reload the receipt
before doing anything else.

Only after commit, call `staged_upload` with the committed file. This enters
the ordinary upload admission path with its current authority, quota and
journal checks. A retry reuses that file and journal. A failed descriptor
does not undo the draft or prove that no physical bytes exist. Never log or
persist returned signing material in a command receipt.
