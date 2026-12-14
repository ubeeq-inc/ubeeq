# Managed AWS website publishing

This unpublished Rust library implements the managed website storage protocol
over installation-supplied S3 and CloudFront KeyValueStore operations. It
uses the same site namespace, immutable object keys, checksums, allowlists,
host mapping, suspension gate and embedding policy as the TypeScript adapter.
It does not provision resources or select an AWS account.

## AWS transport

Enable the `sdk` feature and construct `sdk::AwsStore` with installation-owned
S3, CloudFront and KeyValueStore clients. Use workload identity and enable
SigV4a for KeyValueStore. Supply the expected account, bucket, distribution,
store ARN and live routing function ARN. Supply a viewer response function
ARN for embedding. Inspection checks the bucket's public access settings,
distribution alias, private origin and live function associations before
publication. Clients, credentials and resource names stay outside artifacts.

## Host responsibilities

Bind one `Store` to a trusted profile and workload identity. Verify the
account, private bucket, origin access control, distribution hostname, live
viewer request function and its key value store. When embedding is enabled,
also require the configured viewer response function. Return errors for
incomplete inspections or reads. Only an authoritative missing key may be
treated as absent.

Bind the `Journal` to a tenant, workspace, target revision, approved artifact
and writer lease. Check the current permission, source eligibility and
generation before each mutation. Use a durable conditional write for
`arm`. Reject repeated activation and mismatched releases. A suspension or
resume needs explicit authority and an audit record.

## Publication and recovery

1. Verify the retained archive digest and file manifest. Call `prepare` to
   stage files. Create objects with the SHA-256 checksum, `If-None-Match: *`
   and `Cache-Control: public, max-age=31536000, immutable`. If a conditional
   create races, read back the checksum and length. Keep the old serving
   pointer while preparing a release.
2. Save the prepared digest before calling `activate` with the release.
   Pass `None` only for an authorized unpublish. Each conditional update
   uses the observed version. Never repeat a failed update with a newer
   version without repeating the corresponding scope and ownership checks.
3. After arming, recover an uncertain response through `reconcile`. Confirm
   the marker and public paths separately before advancing local serving
   state. For removal, require public absence. Retain prior bytes and usage
   evidence. Use `set_suspended` for policy changes independent of removal.

## Local checks

Run `cargo test --locked --all-features` in this directory. After the repository build,
run `node scripts/verify-managed-website-hosting-rust.mjs` from the root.
The comparison exercises the TypeScript and Rust implementations against
in-memory stores. It compares object metadata and all key value entries
after publication and after suspension, resume and removal. It never calls
AWS. The SDK tests use loopback servers and synthetic credentials. Live resources
and host integration require separate qualification.
