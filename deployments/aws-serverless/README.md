# Rust application deployment requirements

The reference application uses Rust Lambda archives for every cell and
control plane function. The runtime is `provided.al2023` with an executable
x86-64 Linux `bootstrap` at the root of each ZIP. The customer scope claims
template also requires this format and only accepts
`ClaimsImplementation=rust`. A legacy Node bundle cannot serve as a fallback.

## Readiness

From the repository root, run `npm ci` and
`node scripts/require-rust-backend.mjs` to check readiness without contacting
AWS. The check reads the current checkout and rejects blocked backend
entries or stale parity evidence. Node remains a build tool and a local
reference for differential tests.

The development workflows are manual and restricted to the main branch.
They check parity before requesting AWS credentials. The deployment
workspace scripts and the regional deployment helper also check parity.
The production promotion plan checks the same inventory before synthesis.
The production pipeline still needs a source of verified, immutable Rust
archives before it can promote a release. Keep it inactive until that work
and the remaining parity checks are complete.

## Required inputs

Set the following variables to archive paths for the relevant profile.
The regional helper requires all six. Omit `UBEEQ_LAMBDA_RUNTIME` or set it
to `rust`.

| Profile | Lambda | Archive path variable |
| --- | --- | --- |
| Cell | API | `UBEEQ_RUST_REFERENCE_API_ASSET_PATH` |
| Cell | Web | `UBEEQ_RUST_WEB_ASSET_PATH` |
| Cell | Worker | `UBEEQ_RUST_REFERENCE_WORKER_ASSET_PATH` |
| Cell | Migration | `UBEEQ_RUST_MIGRATION_CELL_ASSET_PATH` |
| Control plane | Operator API | `UBEEQ_RUST_MIGRATION_CONTROL_API_ASSET_PATH` |
| Control plane | Worker | `UBEEQ_RUST_MIGRATION_CONTROL_WORKER_ASSET_PATH` |

CDK synthesis remains available for offline inspection with all required
assets. Synthesis alone does not prove application parity or authorize
deployment. Direct CDK and CloudFormation commands bypass the workflow
readiness check. Use the checked deployment entry points for releases.
