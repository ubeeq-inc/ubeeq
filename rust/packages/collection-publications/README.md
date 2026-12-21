# Collection publications

This self-hostable Rust library implements the native publication
decisions from `packages/core/src/collection-publications.ts` and volume reads
from `packages/runtime/src/retained-preparation-host.ts`. It has no server,
storage client, provider or JavaScript runtime dependency.

## Reading a Collection

1. Authorize the requested tenant, Creator and cell. Load that Creator’s
   current Collections, memberships and Works in one consistent view.
   Validate source keys and the ownership of every Work. Supply the host’s
   identifier collation when constructing `volume::Index`.
2. Call `resolve` to expand a volume. Direct members keep their positions and
   representation pins. Inherited members have a position in the expanded
   order, the parent’s timestamp and no inherited pin. The first occurrence
   wins across nested volumes. Cycles and unavailable children fail the read.
3. Use `Native::eligibility` with the current policy decision, the expected
   Creator and the publications of one Work. Supply deployment aliases from
   trusted configuration. The inventory iterator includes private records.
   A selected publication alone grants no viewer permission.
4. Call `Publication::evaluate` for a saved release. It removes stale
   membership references and evaluates due schedules at the supplied clock.
   An added Work stays excluded until its ID appears in the release snapshot.
   Use `released` separately to check the schedule. Enforce audience,
   entitlement, media custody and visibility again before serving anything.
   Recheck the source revision and all authorization decisions after I/O.

## Writing a plan

`Publication::plan` validates a proposed destination record. Scheduled times
must be in the future. Pass the current ISO time and the host’s local-time
implementation. Use `Utc` when the runtime uses UTC. Member order determines
the inclusion and exclusion lists. A missing eligibility decision excludes
that Work. The caller owns revision checks, persistence, audit and side
effects. Never save the derived read result as a release command.

The serialized fields use the existing camel-case names. Extra destination
fields are preserved by planning. Keep this internal record separate from
the public response. This library changes no existing schema or entry point.

## Local verification

From the repository root, use Node 22.5 or newer and a Rust 2024 toolchain.

```sh
npm ci
npm run build
cargo test --locked --manifest-path rust/packages/collection-publications/Cargo.toml
node scripts/verify-collection-publications-rust-parity.mjs
```

The comparison runs the TypeScript functions and a local Rust example on
synthetic inputs. It performs no external reads or writes.
