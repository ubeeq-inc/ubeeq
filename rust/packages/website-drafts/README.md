# Website gallery drafts

`append_empty_gallery` proposes a new website revision with one empty,
free Works gallery. Pass the trusted workspace ID, site ID and current
revision, the stored website and the proposed gallery. The gallery can
contain only its ID, title, slug, optional parent, kind, access and an empty
publication list. No destination, publishing, hosting or delivery action
is accepted. Other site fields survive the edit.

The host must authorize the editor for the workspace, site, publishing
identity and every referenced document, load those documents in the same
workspace, and bind all reads to its write transaction. Pass only verified
published website snapshots for this workspace and site, newest first.
An empty list means verified empty history. Fail closed if the required
history cannot be obtained. Keep the site revision, actor authority,
history, activity and command receipt under a common conditional commit.
An ambiguous commit requires a receipt lookup before another attempt.

This draft uses the existing `ubeeq-website-routes` contract from #571.
The two branches currently meet at an older base, so Cargo pins that
revision explicitly. Switch the dependency to a local sibling path once
the route library and this draft are on the same branch.

The planner uses the page and gallery routes from the website contract.
It checks design, navigation, embedding, link and publication choices,
keeps history for resources identified by stable IDs and removes an old
redirect if the newly added gallery occupies that path. It rejects foreign
snapshots and malformed typed fields. Errors do not carry page content
or private URLs. The output is a draft. It grants no authority to publish.

After building the packages run
`node scripts/verify-website-drafts-rust.mjs` for the comparison with the
website editor and
`cargo test --locked --manifest-path rust/packages/website-drafts/Cargo.toml`
for independent scope, revision and collision tests.

## Preparing a publication review

`review::dependencies` lists the exact website, supplied policy and
catalogue records, documents, publications and rendition checksums in
the editor's order. Preserve repeated entries. The host must resolve the
snapshot from trusted storage, verify current actor and Creator access,
authorize every dependency and destination, and obtain a current policy
decision. A policy revision by itself does not confer permission.

`review::Review::plan` takes that decision, an opaque host-generated plan
ID, host clock, current website, snapshot metadata, verified byte lengths
by asset ID and resolved targets. Resolve any connection and validate its
provider configuration before calling the library. Include approved,
metadata-stripped public renditions only. Never forward a request body
as an attestation. The host retains the bytes privately and verifies their
checksums. The library rejects inline bytes, unexpected lengths, duplicate
asset IDs, foreign records and mismatched target connections.

The result is an unaccepted 15-minute plan matching the existing
`WebsitePublishPlan` format. The approval covers the snapshot without
binary payloads, ordered target revisions and accounts, optional binding
and policy revision. The storage adapter must atomically persist the plan
and immutable snapshot, verify the fingerprint before use and repeat
authority, source, destination, expiration and policy checks when accepting
the review. A review does not grant access to assets or enqueue a release.

After building, run `node scripts/verify-website-publish-review-rust.mjs`
to compare the full record with the original publishing service. These
fixtures require no accounts, credentials or external destinations.
