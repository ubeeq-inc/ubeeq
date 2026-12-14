// Run before assuming a deployment role or contacting AWS. Always check
// the inventory in this checkout, even when invoked by a workspace script.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { checkBackendParity } from "./backend-parity.mjs";

const root = new URL("../", import.meta.url);
const manifest = JSON.parse(
  readFileSync(new URL("migration/backend-parity.json", root), "utf8"),
);
if ((process.env.UBEEQ_LAMBDA_RUNTIME ?? "rust") !== "rust") {
  throw new Error("Application deployments require Rust Lambda assets.");
}
checkBackendParity(fileURLToPath(root), manifest, { requireParity: true });
