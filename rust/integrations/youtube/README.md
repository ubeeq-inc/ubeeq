# YouTube uploads and channel inventory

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

For manual recovery, read the exact user-selected ID with `Client::video`.
Call `Video::matches_recovery` with the verified channel and reviewed
metadata. The callback must parse the publication time and verify it
against the original attempt and the current clock. The comparison checks
title, description, audience and declarations even during processing.
A match permits further verification only. Keep the user confirmation,
check any existing binding and reload authorization before saving. Use
`Video::verify` for processing status. A metadata match alone cannot
identify which upload produced a video.

The HTTPS transport enforces a 30-second request timeout, rejects redirects,
disables automatic retries and limits JSON replies to 256 KiB. Session
URLs accept only the two reviewed API hosts and a single upload identifier.
The validator rejects ambiguous URLs, duplicate range or location headers
and malformed declarations. Custom transports must preserve these limits
and keep bearer headers, sessions and private video data out of logs.

See the [resumable upload protocol](https://developers.google.com/youtube/data/guides/using_resumable_upload_protocol)
and [video resource](https://developers.google.com/youtube/data/docs/videos).

## Reading a channel inventory

Call `inventory_channel` with a read token and the expected channel ID
from the host's verified connection. The result binds one channel to
its uploads playlist. Use `upload_page` with that same grant, the binding,
an optional opaque page token and a limit from 1 to 50. Recheck the grant
and channel on resume. Keep tokens private and scope each checkpoint to
the account, channel and playlist.

The client resolves the [channel](https://developers.google.com/youtube/v3/docs/channels/list),
reads [playlist items](https://developers.google.com/youtube/v3/docs/playlistItems/list)
and matches [video details](https://developers.google.com/youtube/v3/docs/videos/list)
to the requested IDs in playlist order. Each item preserves its own
privacy setting. Treat a missing detail as a transient failure. Reject
inconsistent ownership, duplicate IDs and unknown privacy values.
Every response has the same 256 KiB bound as upload verification. Choose
a smaller page size for large metadata.

Store each page before advancing its cursor. Detect cycles across pages
and restart an expired scan without deleting previously observed data.
An incomplete scan cannot prove that an item was deleted. Inventory
provides metadata only. It never fetches video bytes, imports Works
or authorizes publication.

Use `playlist_page` for the channel's [playlists](https://developers.google.com/youtube/v3/docs/playlists/list).
Call `playlist_members` with a returned playlist to read ordered references.
Membership can repeat a video or refer to another channel. Verify ownership
against the upload inventory before linking a local item. Refresh existing
uploads with `inventory_details` and read [top-level comments](https://developers.google.com/youtube/v3/docs/commentThreads/list)
with `comment_page`. Preserve the optional `threadId` separately from the
top-level comment `id`. Treat comment bodies as untrusted plain text. The
response includes a reply count. It omits the replies themselves.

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
