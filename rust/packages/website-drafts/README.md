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
