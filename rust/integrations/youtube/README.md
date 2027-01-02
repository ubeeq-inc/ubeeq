# YouTube resumable uploads

This crate implements the transfer protocol used by the TypeScript upload
client. It accepts a validated video description and a source that can
read exact byte ranges. The host owns identity, connection policy, grant
refresh, durable jobs, source custody and encrypted session storage.

## Connecting a channel

Use the [OAuth web flow](https://developers.google.com/youtube/v3/guides/auth/server-side-web-apps)
with an operator-approved or customer registration. Bind the exact local
return path, actor, registration version, callback, PKCE verifier, expiry and
requested access to a single-use state in durable storage. Keep the app secret
and all tokens encrypted. The host must check the actual scopes returned by
the exchange. A refresh that omits scopes or a replacement token keeps the
prior value. Recheck current consent before committing any rotation under
a lease. Never reuse an ambiguous authorization code.

Call `Client::channel` to [check the authenticated channel](https://developers.google.com/youtube/v3/docs/channels/list)
before associating a grant and before uploading. Multiple candidates require
a new review. Do not reassign an existing connection when the returned ID
changes. The adapter does not store grants or enable any operation.

## Using the client

1. Select a single immutable video version. Verify the source checksum,
   destination channel, consent, audience and upload scope. Require an
   explicit notification choice. The optional synthetic-media field
   supports older records. A host can require it for new reviews.
2. Persist an initiation attempt before calling `Client::initiate`.
   Persist the returned session under encryption before transferring bytes.
   On `AmbiguousInitiation` retain the attempt for reconciliation. Repeating
   the POST can start another upload.
3. Call `Client::transfer` with the same session on each bounded turn.
   Implement `Source::authorize` with current permissions, cancellation
   and lease checks. Bind each read to the original version. Commit each
   reported offset or video ID with the operation fence in `checkpoint`.
4. When a video ID is available, use `Client::video` and `Video::verify`
   to check the channel, processing state, audience and declarations.
   Report confirmation only after checking the current grant again.
   Keep separate evidence for a failed or uncertain result.

The client probes the accepted offset on every turn. A full offset without
an ID still requires a later probe. A lost checkpoint or upload response
can be recovered by probing the same session before another read. Never
infer that an expired session means no video exists.

The HTTPS transport enforces a 30-second request timeout, rejects redirects,
disables automatic retries and limits JSON replies to 256 KiB. Session
URLs accept only the two reviewed API hosts and a single upload identifier.
The validator rejects ambiguous URLs, duplicate range or location headers
and malformed declarations. Custom transports must preserve these limits
and keep bearer headers, sessions and private video data out of logs.

See the [resumable upload protocol](https://developers.google.com/youtube/data/guides/using_resumable_upload_protocol)
and [video resource](https://developers.google.com/youtube/data/docs/videos).

## Local verification

Run the following from the repository root after `npm ci` and `npm run build`.

```sh
cargo test --locked --manifest-path rust/integrations/youtube/Cargo.toml
node scripts/verify-youtube-upload-rust.mjs
```

The comparison drives both clients with the same in-memory responses.
It checks request bodies, ranges, notifications, safe errors, source reads
and checkpoints. Separate Rust tests cover cancellation and interrupted
writes. No credentials or external destination are required.
