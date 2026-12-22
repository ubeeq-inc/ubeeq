# Collection metadata records for DynamoDB

This crate reads the existing upper-case partition schema and produces
conditional writes for a host transaction. It has no client, table name
or credential access. It does not authorize, migrate or commit data.

## Reading

Bind the table to the verified installation and home cell. Construct
`Partition` with trusted tenant, Creator and collection identifiers.
Read all pages of its base partition with strong consistency. Pass the
complete rows to `load`. Empty partitions start at revision zero. The
`STATE` row binds the Creator and revision. Each child sort key consists
of its group and ID. Commands, observations, audit, provenance and
execution history are append-only. Fail closed on duplicate or misbound
records, missing headers, conflicting versions or incomplete history.

The route graph belongs to the installation at `GRAPH_PK` and `GRAPH_SK`.
Use a strongly consistent read and pass only a confirmed absent record
as `None`. Never use a filtered tenant graph or expose the complete graph
to a caller. A paginated query is not a snapshot. Recheck the header
after the final page or use an equivalent consistency fence.

## Saving

Call `Partition::writes` with the current state, preconditions and a plan
from the collection metadata service. Add the returned rows to one
atomic host transaction. Every row requires its guard.

| Guard | Required condition at the exact partition and sort key |
| --- | --- |
| Absent | The item does not exist. |
| Header | The saved revision and Creator still match. |
| Previous | The row still holds the original value in the same group. |
| Graph | The graph still has the expected revision. |

Also check current identity, permissions for every actor, collection,
aliases, organization, all adapter inputs, revision and lease ownership.
Commit any new collection and graph with the metadata. Check the final
item count with `check_budget`, enforce the complete encoded transaction
byte limit and reject duplicate keys. Never split these writes to bypass
a limit. Resolve ambiguous outcomes through the retained command receipt.
A concurrent mutation requires a fresh read and revalidation.

The adapter keeps the original row names, grouping, IDs, graph and
history. It rejects attempts to drop a mutable record from the projection.
Use detached or superseded states for retained records. The per-item
350,000-byte JSON guard includes the header, keys and wrapper.

## Local validation

Run `cargo test --locked --manifest-path rust/adapters/aws-collection-metadata/Cargo.toml`.
After the workspace build, run
`node scripts/verify-collection-metadata-store-rust.mjs` for a comparison
with the original adapter using a local paginated client fixture. Host
tests must still exercise the actual conditions and authority checks.
