#!/usr/bin/env bash
set -euo pipefail

archive_dir=$(mkdir -p "${1:?Provide an artifact directory}" && cd "$1" && pwd)
repository=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

# Lambda's provided.al2023 runtime requires a compatible Linux x86-64 build.
source /etc/os-release
if [[ "$ID" != amzn || "$VERSION_ID" != 2023 || "$(uname -m)" != x86_64 ]]; then
  echo "Build the Rust Lambda packages on Amazon Linux 2023 x86-64." >&2
  exit 1
fi

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

verify_bootstrap() {
  local binary=$1
  LC_ALL=C readelf -h "$binary" | grep -q 'Advanced Micro Devices X86-64'
}

(
  cd "$repository/deployments/aws-serverless/migration-control-rust"
  cargo build --locked --release --features worker
  while read -r binary package; do
    archive="$scratch/$package-rust.zip"
    install -m 0755 "target/release/$binary" "$scratch/bootstrap"
    verify_bootstrap "$scratch/bootstrap"
    zip -j "$archive" "$scratch/bootstrap"
    test "$(unzip -Z1 "$archive")" = bootstrap
    unzip -tq "$archive"
  done <<'PACKAGES'
bootstrap migration-control-api
migration-worker migration-control-worker
migration-cell migration-cell
reference-api reference-api
reference-worker reference-worker
PACKAGES
)

(
  cd "$repository/deployments/aws-serverless/reference-web-rust"
  cargo build --locked --release
  mkdir "$scratch/web"
  node package-assets.mjs "$scratch/web/assets"
  install -m 0755 target/release/bootstrap "$scratch/web/bootstrap"
  verify_bootstrap "$scratch/web/bootstrap"
  cd "$scratch/web"
  zip -r "$scratch/reference-web-rust.zip" bootstrap assets
  unzip -tq "$scratch/reference-web-rust.zip"
  unzip -p "$scratch/reference-web-rust.zip" assets/workspace.html >/dev/null
)

for archive in "$scratch"/*.zip; do
  mv "$archive" "$archive_dir/"
done
