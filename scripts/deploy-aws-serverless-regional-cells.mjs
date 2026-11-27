import { execFileSync } from "node:child_process";
import { statSync } from "node:fs";
import { resolve } from "node:path";

const required = (name) => {
  const value = process.env[name];
  if (!value) throw new Error(`Missing required deployment configuration: ${name}`);
  return value;
};
const output = (region, stack, key) => execFileSync("aws", ["cloudformation", "describe-stacks", "--region", region, "--stack-name", stack, "--query", `Stacks[0].Outputs[?OutputKey=='${key}'].OutputValue | [0]`, "--output", "text"], { encoding: "utf8" }).trim();
const runtime = process.env.UBEEQ_LAMBDA_RUNTIME;
if (runtime && runtime !== "rust" && runtime !== "node") {
  throw new Error("UBEEQ_LAMBDA_RUNTIME must be rust or node.");
}
const rustAssets = {};
for (const name of [
  "UBEEQ_RUST_MIGRATION_CONTROL_API_ASSET_PATH",
  "UBEEQ_RUST_MIGRATION_CONTROL_WORKER_ASSET_PATH",
  "UBEEQ_RUST_MIGRATION_CELL_ASSET_PATH",
  "UBEEQ_RUST_REFERENCE_API_ASSET_PATH",
  "UBEEQ_RUST_REFERENCE_WORKER_ASSET_PATH",
  "UBEEQ_RUST_WEB_ASSET_PATH",
]) {
  if (runtime === "node") {
    rustAssets[name] = "";
  } else if (runtime === "rust") {
    const path = resolve(required(name));
    if (!statSync(path, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`Missing Rust Lambda archive for ${name}: ${path}`);
    }
    rustAssets[name] = path;
  }
}
const run = (workspace, env) => {
  const command = runtime === "rust"
    ? ["exec", "--workspace", workspace, "--", "cdk", "deploy", "--require-approval", "never"]
    : ["run", "deploy", "--workspace", workspace, "--", "--require-approval", "never"];
  execFileSync("npm", command, { stdio: "inherit", env: { ...process.env, ...rustAssets, ...env } });
};

const sourceRegion = required("UBEEQ_SOURCE_REGION");
const destinationRegion = required("UBEEQ_DESTINATION_REGION");
const controlRegion = required("UBEEQ_CONTROL_REGION");
const sourceStack = required("UBEEQ_SOURCE_STACK");
const destinationStack = required("UBEEQ_DESTINATION_STACK");
const controlStack = required("UBEEQ_CONTROL_STACK");
const operator = required("UBEEQ_MIGRATION_OPERATOR_PRINCIPAL_ARN");
const sourceCellId = required("UBEEQ_SOURCE_CELL_ID");
const destinationCellId = required("UBEEQ_DESTINATION_CELL_ID");

// The control plane and cells share the reference API Lambda asset. Package it
// before the first CDK synthesis so the control-plane deployment can stage it.
if (runtime !== "rust") {
  execFileSync("npm", ["run", "package:lambda", "--workspace", "@ubeeq/reference-api"], { stdio: "inherit", env: process.env });
}

run("@ubeeq/deployment-aws-serverless-multi-cell", {
  STACK_NAME: controlStack,
  UBEEQ_CONTROL_PLANE_REGION: controlRegion,
  UBEEQ_MIGRATION_OPERATOR_PRINCIPAL_ARN: operator,
});
const routingTable = output(controlRegion, controlStack, "RoutingDirectoryTableName");
const routingArn = output(controlRegion, controlStack, "RoutingDirectoryTableArn");
const workerRole = output(controlRegion, controlStack, "MigrationControlWorkerRoleArn");
const deployCell = (region, stack, cellId, baseUrl) => run("@ubeeq/deployment-aws-serverless-single-cell", {
  STACK_NAME: stack,
  UBEEQ_DEPLOYMENT_REGION: region,
  UBEEQ_CELL_REGION: region,
  UBEEQ_CELL_ID: cellId,
  UBEEQ_REFERENCE_API_PUBLIC_BASE_URL: baseUrl,
  UBEEQ_ROUTING_DIRECTORY_TABLE_NAME: routingTable,
  UBEEQ_ROUTING_DIRECTORY_TABLE_ARN: routingArn,
  UBEEQ_ROUTING_DIRECTORY_REGION: controlRegion,
  UBEEQ_MIGRATION_CONTROL_WORKER_PRINCIPAL_ARN: workerRole,
  UBEEQ_RUNTIME_REVISION: process.env.CODEBUILD_RESOLVED_SOURCE_VERSION || process.env.GITHUB_SHA || "unversioned",
});
deployCell(sourceRegion, sourceStack, sourceCellId, process.env.UBEEQ_SOURCE_BASE_URL || "");
deployCell(destinationRegion, destinationStack, destinationCellId, process.env.UBEEQ_DESTINATION_BASE_URL || "");
const sourceBucket = output(sourceRegion, sourceStack, "SourceStoreName");
const destinationBucket = output(destinationRegion, destinationStack, "SourceStoreName");
const sourceFunction = output(sourceRegion, sourceStack, "MigrationCellFunctionArn");
const destinationFunction = output(destinationRegion, destinationStack, "MigrationCellFunctionArn");
run("@ubeeq/deployment-aws-serverless-multi-cell", {
  STACK_NAME: controlStack,
  UBEEQ_CONTROL_PLANE_REGION: controlRegion,
  UBEEQ_MIGRATION_OPERATOR_PRINCIPAL_ARN: operator,
  UBEEQ_MIGRATION_BUCKET_ARNS: `arn:aws:s3:::${sourceBucket},arn:aws:s3:::${destinationBucket}`,
  UBEEQ_MIGRATION_FUNCTION_ARNS: `${sourceFunction},${destinationFunction}`,
});
