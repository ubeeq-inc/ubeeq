# Announcement imports

Use this library to check private historical imports. It can list sources and
validate a selection without granting permission to publish or send anything.
It contains no HTTP server, vendor client, storage or background process.

## Discovery

A host authenticates the actor, resolves the Creator and connection inside the
current tenant and cell, and checks the grant, holds and cooldown. Derive a
`Discovery` from that context. Call `validate` before delegating to a
`SourceReader`. Select a trusted reader for the requested provider. A reader
must recheck access to the remote identity, apply provider limits during the
read, and return only display fields. Never use an arbitrary request URL.

Recheck authority and the read generation after the await. Use
`Discovery::verify` with the fresh context. A mismatch, duplicate source or
ambiguous author rejects the whole result. Only the `items` array is serialized.
A source can omit its Creator for existing account-level formats. This does
not change the binding in the enclosing request. All fields intended for
display must already be safe to share with this actor. Pass only typed errors
across the boundary and persist a provider cooldown before acknowledging
a throttled read.

The reader contract covers Tumblr, Discord and DeviantArt. It accepts at most
1,000 sources, 25 containers and 1,000 authors per source, with a 4 MiB budget
for the serialized source entries and separators. A reader must page or reject
oversized observations and must never silently drop unauthorized alternatives
to make a selection valid.

## Reading activity

A host can supply an `activity::Reader` independently of discovery.
Construct an `activity::Target` from a post in the actor's private
import history. Use only a cursor linked to a page in the current
generation. Resolve the source and author with `activity::Request::new`
against a fresh verified listing. Acquire a bounded lease and recheck
authority before calling the reader. The source URL is display metadata.
Select the remote origin, endpoint and credential from trusted registration
and connection data.

The reader returns normalized counts, activity and the next cursor.
Carry the original request in its response. Call `Request::verify` with
a new verified listing after the await and recheck the lease, authority,
history revision and page generation before committing. Keep reader
requests, raw provider errors and credentials out of HTTP responses and
logs. The host owns throttling, cursor ancestry and durable writes.

The result allows up to 500 distinct activity items and 500 reaction
counts. Counts must be nonnegative safe integers. Reject a repeated
cursor, credentialed display links and unknown activity fields. Limit
the serialized page to 1 MiB including JSON escapes. Apply input limits
at the transport boundary before decoding. The discovery response still
serializes only its source items.

## Selection

Use `Scope::validate` and `require_preview` with the same timezone as the
host. Select explicit UTC for UTC services. Pass the current authorization
revision and time from the server. Verify that the submitted source and
authors exist in a fresh listing. Filter normalized candidates with
`Scope::excludes` using the inclusive start and exclusive end of the window.
An undated record is eligible only with explicit metadata selection.
Reject malformed dates before normalization.

The wire contract follows `packages/integrations/src/import-capabilities.ts`.
Require date strings and nonempty string candidate keys, including in stored
previews. Reject corrupt values even when JavaScript coercion might accept
them. Keep the original scope for comparison and persistence. An import host
can impose smaller limits. Before enqueuing any work, check explicit consent
and persist the private job and request identity together. Recheck authority
before every subsequent provider read or mutation.

## Scanning a historical preview

Resolve a verified listing, one validated source and the selected authors.
A `preview::Scan` accepts up to 25 pages and 200 candidates. Supply a
continuation only after verifying its saved actor, Creator, grant, scope,
expiry and prior checkpoint. Never pass an arbitrary client cursor to a
reader.

For each `Scan::request`, recheck current authority, account holds and
the connection's retry deadline. Have the scoped `preview::Reader` fetch
one page. Bound the response before decoding and use the provider's
configured origin. Do not log or persist the wire body. Construct
`preview::Post` from normalized records. Construction drops ephemeral
retrieval data. The scan rejects unknown fields, sensitive reference
parameters, invalid source data, unsupported layout, and claims of
local ownership. Newly read files have no managed asset identity.
Activity references now reject credential-bearing query parameters too.

Call `Scan::accept` with total elapsed milliseconds from a monotonic
clock. A scan stops at the selected limits, 60 seconds or 1,000 scanned
posts, checked between pages. A page can contain at most 1,000 posts.
On partial pages, use item checkpoints where supplied. Keep an opaque
provider checkpoint separate from the continuation shown to users.
The host exchanges that continuation for a private, expiring token.

After the last page, repeat discovery and pass the fresh listing to
`Scan::finish`. A changed grant or selected source invalidates the scan.
Source keys follow `importedSourceKey` in the core package, including its
ordered container tuple and stable provider origin. An undated post
selected as metadata loses its snapshot and retrieval references.
Deduplication preserves the first normalized observation for each key.

Apply existing associations, exclusions, explicit relationships and
ownership checks before admitting a candidate. A provenance-only author
requires an independently verified association. A host must restrict
the result to the importer, keep provider checkpoints private, and save
the reviewed selection conditionally. No post, media copy, attachment
or publication is created by the scan.

## Verification

Run `cargo test --locked --manifest-path rust/packages/announcement-imports/Cargo.toml`.
After `npm ci` and `npm run build`, run
`node scripts/verify-announcement-import-rust.mjs` to compare the original
packages and Rust on the same synthetic scopes, preview selections and
normalized historical posts from all three supported providers.
