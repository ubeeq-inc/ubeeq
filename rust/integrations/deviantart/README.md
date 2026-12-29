# DeviantArt gallery preparation

This crate computes local proposals from a single account and Work.
It makes no provider requests, starts no worker and stores no credentials.

## Host contract

1. Authenticate the actor and select the authorized tenant, Creator, home
   cell, Work and account. Verify the current remote subject, connection,
   entitlement, rights, content classification and expected gallery access.
   These checks belong to the host. Never use a request body as inventory.
2. Load complete, ordered `Records` under the same scope. Load the current
   account's galleries, remote publication history and jobs, and the Work's
   canonical publications and saved intents. Retain deletion evidence.
   `Inventory::load` checks record identities and rejects cross-scope joins.
3. Review explicit targets together with any required gallery placements.
   `Inventory::plan` groups regular galleries and keeps restricted audiences
   separate. A replacement can move one unambiguous exclusive copy.
   `KeepInProgress` means leave the existing record and schedule untouched.
   Missing, removed and uncertain destinations cannot accept a new placement.
4. For `Prepare`, resolve the proposed identity against the authoritative
   store, including records missing from an index. A stable copy ID carries
   no authority. Commit a new remote placeholder only if its key is absent.
   The canonical copy starts private. Insert `asset_if_absent` only after
   checking the existing asset and its owner. Apply the proposed changes in
   memory to the transaction snapshot before deriving any sibling intent.
   Preserve IDs, custom metadata and existing remote evidence.
5. For edits, check required destinations and the proposed audience, call
   `check_edit` before preparing additional copies, then call `edit_intents`
   on the staged snapshot. Require explicit permission to create more copies.
   Treat a conflict, incomplete inventory or ambiguous binding as a reason
   to reload and review. Never guess which publication to change.
6. Commit the whole proposal under the original revision and current
   authorization with conditional writes, a replay receipt and an audit.
   Guard against added rows as well as changes to existing ones. Discard
   the proposal on a failed precondition. Reconcile uncertain writes before
   retrying. A pending placeholder or desired status proves no remote effect
   and cannot authorize an upload, publication or audience change.

The `metadata` module produces separate rich and plain descriptions. It
keeps text and safe links, removes unsupported markup and bounds input,
depth and node count. A host can prefer the authored body for a gallery
draft or call `body` as a fallback for an editor without a description.

Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`
from this directory. The tests use synthetic records only.

## Comparing observed metadata

Call `metadata::compare(publication, desired, legacy)` only with a
verified publication and its corresponding account and remote record.
The caller owns scope checks, freshness and the final write decision.
The optional legacy input contains previously observed provider fields.
An inactive copy, a different destination or an empty request gives
`Observation::Unknown`.

The result is `Matches` when the requested observations agree and
`Differs` if any known field differs. A missing field makes the result
`Unknown` unless another field proves a difference. The comparison
checks reconciled titles, descriptions and tags before legacy values.
It accounts for the stored description format, omitted tags and explicit
options. An identified successful submission can supply option defaults.
Saved local edits provide no evidence of the remote state.

Keep review pending on incomplete evidence or a normalization error.
A difference is a reason to review the records. It grants no permission
to contact a provider, retry a request or overwrite remote changes.

## Publication history

`history::Journal::load` takes the authorized scope and the complete
account job history, in the same order as the source. Reject duplicate
IDs, an invalid binding or an incomplete journal. Verify grants and
resolve each journal under the active home cell before calling. A
matching local ID alone cannot authorize a connection.

`project` separates two results. The view includes a verified status
check, metadata retry state, gallery readback and any still-current
review indicator. Only matching publication, Work and account evidence
may contribute. The optional repair contains the proposed canonical
row for an already pending tag update. Guard that write with the
publication and job versions and the current authorization. Never
save the derived view as history or dispatch a second request from
it. The caller supplies the trusted time and the local effective
metadata when it exists.

`intent` requires observations for this Work and account only. It
promotes a draft in the view only after a unique, sufficiently recent
live observation. It preserves explicit gallery edits. There is no
remote write, automatic retry or permanent intent mutation.

The library expects trusted persisted publications and redacted job
diagnostics. Hosts must keep credentials and private transport fields
out of these snapshots and enforce their normal response allowlists.
Only the documented verification and tag diagnostics are projected
from job payloads. Field order follows the stored payload.

`metadata::comparable` normalizes only the supplied content fields for
local reconciliation. Store the raw evidence independently. Exclude
transport data and remote identity fields before comparison.

## Metadata readback

`readback::deviation` accepts one verified merged provider record and a
canonical deviation UUID. It preserves the difference between missing
gallery evidence and an observed empty gallery list. Use
`readback::draft` for a bounded Sta.sh page and an exact `stash:<item>`
identity. Only a single matching unpublished item can supply draft
metadata. The parser decodes embedded JSON without executing script.
It rejects malformed data, unknown editor formats and unsupported nodes.

An empty array is positive evidence that a draft has no tags. A missing
list leaves the previous tags unresolved. If the operation needs verified
tags, call `Observation::missing_tags_id`. An ID requires a second,
authenticated read with the same grant. Pass the rows to `supply_tags`.
A missing or ambiguous match must block any edit that could replace tags.
A malformed entry invalidates the entire list to avoid partial replacement.

Keep all raw metadata private, compare authors against the bound account
and recheck scope before each read and at commit. Apply transport size
limits before parsing. These functions do not authenticate the account.
Treat returned descriptions as untrusted input. The TipTap decoder
escapes text and filters link protocols, while legacy HTML still requires
the host's sanitization before display. The reader accepts up to 2,000,000
page bytes, 1,048,576 UTF-16 description units and 50,000 document nodes
and marks. The JSON decoder's nesting limit also applies.

## Read-only inventory

Use `inventory::gallery_url` only with the authorized account name and
folder ID. Authenticate independently, reject redirects, bound response
bytes and recheck the account before each page. Start at offset zero.
`inventory::gallery_page` projects the ordered IDs and titles from up to
24 entries and accepts only a strictly advancing numeric continuation.
Set a page budget in the caller. Discard the entire pending observation
if any page fails. Reaching the final page cannot establish visibility
of restricted Works.

Use `inventory::verified_count` on the exact matching folder's fresh
`size` field. Missing, boolean, blank, fractional and out-of-range
counts are unknown. Never infer emptiness from an unknown count.
A zero count alone cannot authorize deletion.

## Folder creation and removal

The `folders` module has no transport. Authenticate the selected account,
check its ownership and grant before each read and write, limit response
bytes before parsing, and use only fresh responses for that request.
Keep authorization headers, user input and provider replies private.

Use `Creation::new` for an explicitly regular folder. Confirm that the
audience and any parent are allowed before posting the encoded form to
the supplied URL. Unsupported kinds return an error. Pass a successful
reply to `receipt` for the new ID and name.

Start `Scan::new` with the verified username and selected folder ID.
Follow `Progress::Next` using the URL generated by the scan. The scan
accepts up to 200 pages, 10,000 folders and ten levels of nesting. A
missing or ambiguous page invalidates the scan. `Missing` means no
matching folder was visible through this grant. It permits no remote
write and cannot prove deletion or establish ownership by itself.

For an explicitly approved removal only, call `Present::probe` after
the complete scan. Default galleries, unknown or positive counts, and
children block the probe. Pass the single-item query's raw response to
`removal_url`. Only an empty array and explicit end of results allow
a removal URL. Recheck authority, identity and any conflicting jobs at
dispatch. Remote changes can still race these reads. Post an empty form
once and require `removed` to verify the successful response.

In both flows record the intended effect and fence concurrent writers
durably before submission. If a write might have reached the provider,
including when a receipt is invalid or lost, reconcile with a fresh
inventory before deciding whether another attempt is safe.

## Visitor links

Use `folders::public_url` with a verified username, folder ID and the
folder metadata. Supply a previous visitor URL only for the same account
and folder. The adapter validates the owner and numeric page, then
returns a canonical HTTPS URL without credentials, query or fragment.
A nonnumeric ID with no verified page returns `None`. Hosts may link to
the separate `folders::gallery_index` as an account overview. Neither
link establishes visibility, access rights or successful publication.
