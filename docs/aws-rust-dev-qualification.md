# Ubeeq Single-Cell & Multi-Cell Rust Dev Qualification

Single-cell, multi-cell and isolated live conformance workflows require manual
dispatch on `main` with `confirm-dev-mutation` checked.
A merge alone never starts live qualification. The strict backend parity inventory
must pass before the Rust build and test jobs start. Only the protected live job
can request AWS credentials. Keep live qualification on hold until the runtime
replacement has been reviewed and deployment is authorized. Node tooling used
by CI and CDK runs on the build host. All application Lambda handlers must use
the packaged Rust bootstrap.

- **Target AWS Dev Account:** `ubeeq-dev` (`929394209446`)
- **Verified Base Revision (`origin/main`):** `9ed30218019692d7022030342dd8dd6b5f11a427`
- **Out of Scope:** Production accounts/stacks and separately deployed landing pages.

---

## Profile 1: Single-Cell (`UbeeqStandaloneRustDev` in `us-east-2`)

- **Workflow:** `.github/workflows/aws-dev-single-cell-rust.yml` (protected environment: `ubeeq-dev-single-cell-rust`, gated to `refs/heads/main`)
- **Latest Passing `main` Run:** [`46202376957`](https://github.com/ubeeq-inc/ubeeq/actions/runs/46202376957) (`head_sha: 9ed30218019692d7022030342dd8dd6b5f11a427`, conclusion: `success`)

| Lambda Construct | Rust Artifact (`provided.al2023` / `bootstrap` / `x86_64`) | Trigger | Qualification Coverage |
| :--- | :--- | :--- | :--- |
| `ReferenceApi` | `reference-api-rust.zip` (`reference-api-rust-al2023-x86-64`) | API Gateway HTTP API + Function URL | `/health` (`ok == true`), `/api/health` via web proxy |
| `ReferenceWeb` | `reference-web-rust.zip` (`reference-web-rust-al2023-x86-64`) | API Gateway HTTP API | `/health` (`status == "ok"`, JSON), `/api-configuration`, `/workspace` (`<main id="workspace">`) |
| `ReferenceWorker` | `reference-worker-rust.zip` (`reference-worker-rust-al2023-x86-64`) | SQS `JobsQueue` + EventBridge `RecoverySchedule` | **Added in this PR:** live `lambda:InvokeFunction` with `RecoverySchedule` ARN verifying `StatusCode == 200`, no `FunctionError`, `.batchItemFailures == []` |
| `MigrationCell` | `migration-cell-rust.zip` (`migration-cell-rust-al2023-x86-64`) | Direct IAM invocation | Verified `provided.al2023` / `bootstrap` / `x86_64` in synth & deployed config |

**Single-Cell Status & Next Step:** Existing `main` run `46202376957` passed all API/web checks. Because `qualify` is intentionally gated to `refs/heads/main`, an authorized dispatch of `aws-dev-single-cell-rust.yml` on `main` will record the live `ReferenceWorker` trigger invocation (requires `lambda:InvokeFunction` and `events:DescribeRule` on `UBEEQ_DEV_LIVE_ROLE_ARN`).

---

## Profile 2: Multi-Cell (`UbeeqSelfHostDev`, `UbeeqSelfHostDevEuCentral1`, `UbeeqMultiCellDev`)

- **Workflow:** `.github/workflows/aws-dev-multi-cell-live.yml` (protected environment: `ubeeq-dev-multi-cell-live`)
- **Latest Passing `main` Run:** [`46195654523`](https://github.com/ubeeq-inc/ubeeq/actions/runs/46195654523) (`head_sha: 1ac46ce802f29ffd76a4fe66d2c77faeec5affb6`, conclusion: `success`)

| Stack (Region) | Lambda Construct | Rust Artifact (`provided.al2023` / `bootstrap` / `x86_64`) | Trigger | Qualification Coverage |
| :--- | :--- | :--- | :--- | :--- |
| `UbeeqSelfHostDev` (`us-east-2`) | `ReferenceApi`, `ReferenceWeb`, `ReferenceWorker`, `MigrationCell` | `reference-api`, `reference-web`, `reference-worker`, `migration-cell` | HTTP API, SQS/EventBridge, IAM | `test:live` (`@ubeeq/adapter-aws`) + `test:aws` (`@ubeeq/reference-api`) + cross-cell migration proof |
| `UbeeqSelfHostDevEuCentral1` (`eu-central-1`) | `ReferenceApi`, `ReferenceWeb`, `ReferenceWorker`, `MigrationCell` | `reference-api`, `reference-web`, `reference-worker`, `migration-cell` | HTTP API, SQS/EventBridge, IAM | `test:live` (`@ubeeq/adapter-aws`) + `test:aws` (`@ubeeq/reference-api`) + cross-cell migration proof |
| `UbeeqMultiCellDev` (`us-east-2`) | `MigrationControlApi` | `migration-control-api-rust.zip` (`migration-control-api-rust-al2023-x86-64`) | IAM Function URL | `examples/aws-serverless/multi-cell/test-live-migration.mjs` (disposable migration + replay safety) |
| `UbeeqMultiCellDev` (`us-east-2`) | `MigrationControlWorker` | `migration-control-worker-rust.zip` (`migration-control-worker-rust-al2023-x86-64`) | SQS `MigrationCommandsQueue` | `examples/aws-serverless/multi-cell/test-live-migration.mjs` (terminal completion + idempotent replay) |

**Multi-Cell Status & Next Step:** Run `46195654523` passed full two-region cell verification and the live disposable cross-cell migration & replay proof in account `929394209446`. Dispatch `aws-dev-multi-cell-live.yml` on `main` after authorization to re-pin against the latest `main` SHA.
