# Source this file with the absolute directory of reviewed Lambda archives.
ubeeq_load_rust_lambdas() {
  local directory=$1 package variable archive
  while read -r package variable; do
    archive="$directory/$package-rust.zip"
    if [[ ! -s "$archive" ]]; then
      echo "Missing Rust Lambda archive: $archive" >&2
      return 1
    fi
    export "$variable=$archive"
  done <<'PACKAGES'
migration-control-api UBEEQ_RUST_MIGRATION_CONTROL_API_ASSET_PATH
migration-control-worker UBEEQ_RUST_MIGRATION_CONTROL_WORKER_ASSET_PATH
migration-cell UBEEQ_RUST_MIGRATION_CELL_ASSET_PATH
reference-api UBEEQ_RUST_REFERENCE_API_ASSET_PATH
reference-worker UBEEQ_RUST_REFERENCE_WORKER_ASSET_PATH
reference-web UBEEQ_RUST_WEB_ASSET_PATH
PACKAGES
  export UBEEQ_LAMBDA_RUNTIME=rust
}
