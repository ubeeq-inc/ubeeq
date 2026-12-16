import assert from "node:assert/strict";
import { realpathSync } from "node:fs";

const name = "ubeeq-ecmascript-date";

// A lockfile may also contain other revisions through transitive dependencies.
// Follow the normal import of the driver we built, independently of package order.
export function dateParseLibrary(metadata, manifest) {
  const { packages, resolve } = metadata;
  const root = packages.find((pkg) => pkg.id === resolve.root);
  assert.ok(root, "Expected a concrete date parity driver package");
  assert.equal(
    realpathSync(root.manifest_path),
    realpathSync(manifest),
    "Cargo root differs from the date parity driver",
  );
  if (root.name === name) return root;
  const driver = resolve.nodes.find((node) => node.id === root.id);
  assert.ok(driver, "Missing date parity driver dependency graph");
  const edges = driver.deps.filter(
    (dep) =>
      dep.name === "ubeeq_ecmascript_date" &&
      dep.dep_kinds.some(({ kind }) => kind === null),
  );
  assert.equal(
    edges.length,
    1,
    "Expected one normal ubeeq_ecmascript_date import",
  );
  const library = packages.find((pkg) => pkg.id === edges[0].pkg);
  assert.equal(library?.name, name, "Unexpected date library package");
  return library;
}
