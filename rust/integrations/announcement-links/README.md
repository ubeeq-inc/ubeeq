# Announcement source links

Use this adapter to choose the first known public link for a private
announcement. It has no HTTP client, credential store or dispatch path.

The caller authenticates the actor, checks current access to the Creator
in the tenant and home cell, and reads the current sources in one guarded
snapshot. Pass the same Work, attached assets, assigned accounts and
publications that were authorized for this request. Never take the origin,
account, website host or remote identity from the request body. Keep only
public fields when projecting connections.

* For a Work, pass an optional unsigned playback link from
  `bunny::playback` to `Site::work`. The latter also checks live
  publications in descending update order, retaining input order for
  ties. If there is no candidate, call `external` with current asset and
  account IDs in the order returned by the authorized catalogue.
* For a collection, try `Site::collection` first, then `delivery` using
  current membership and the most recent delivery records. A bound
  collection ID takes precedence over the legacy title match.
* An error means the selected evidence needs reconciliation. An empty
  result allows the caller to consider the next source. Resolve platform
  labels in the host and validate link durability again when rendering.
  Receiving a link never authorizes publication or access to the source.

Run `cargo test --locked --manifest-path rust/integrations/announcement-links/Cargo.toml`
from the repository root. The tests use synthetic records only.
