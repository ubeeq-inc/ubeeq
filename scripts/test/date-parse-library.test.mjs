import assert from "node:assert/strict";
import { test } from "node:test";
import { dateParseLibrary } from "../date-parse-library.mjs";

const manifest = import.meta.filename;
const name = "ubeeq-ecmascript-date";
const root = { id: "driver", name: "consumer", manifest_path: manifest };
const direct = { id: "direct", name };
const indirect = { id: "other", name };
const edge = {
  name: "ubeeq_ecmascript_date",
  pkg: direct.id,
  dep_kinds: [{ kind: null, target: null }],
};
function graph(deps, packages = [indirect, root, direct]) {
  return {
    packages,
    resolve: { root: root.id, nodes: [{ id: root.id, deps }] },
  };
}

test("the standalone driver measures its own library", () => {
  const driver = { ...root, name };
  assert.equal(
    dateParseLibrary(graph([], [indirect, driver]), manifest),
    driver,
  );
});

test("the consumer measures its normal import regardless of order, aliases or dev dependencies", () => {
  const alias = { ...edge, name: "legacy", pkg: indirect.id };
  const dev = { ...edge, pkg: indirect.id, dep_kinds: [{ kind: "dev" }] };
  for (const packages of [
    [indirect, root, direct],
    [direct, root, indirect],
  ]) {
    assert.equal(
      dateParseLibrary(graph([alias, edge, dev], packages), manifest),
      direct,
    );
  }
});

test("other roots and manifests cannot supply evidence", () => {
  assert.throws(
    () => dateParseLibrary(graph([edge], [direct]), manifest),
    /concrete/,
  );
  assert.throws(
    () => dateParseLibrary(graph([edge]), import.meta.dirname),
    /Cargo root/,
  );
  const missing = graph([edge]);
  missing.resolve.nodes = [];
  assert.throws(() => dateParseLibrary(missing, manifest), /dependency graph/);
});

test("missing, dev-only, build-only, renamed and ambiguous imports fail closed", () => {
  for (const deps of [
    [],
    [{ ...edge, dep_kinds: [{ kind: "dev" }] }],
    [{ ...edge, dep_kinds: [{ kind: "build" }] }],
    [{ ...edge, name: "another" }],
    [edge, { ...edge, pkg: indirect.id }],
  ]) {
    assert.throws(() => dateParseLibrary(graph(deps), manifest), /one normal/);
  }
});

test("a missing or different target cannot impersonate the date library", () => {
  for (const pkg of ["missing", root.id]) {
    assert.throws(
      () => dateParseLibrary(graph([{ ...edge, pkg }]), manifest),
      /Unexpected date library/,
    );
  }
});
