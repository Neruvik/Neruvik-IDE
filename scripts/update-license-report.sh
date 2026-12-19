#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

work=$(mktemp -d licenses/.report.XXXXXX)
trap 'rm -rf "$work"' EXIT

cargo fetch --locked
cargo about generate --workspace --all-features --locked --offline --fail --config scripts/licenses.toml --output-file "$work/raw.html" scripts/license-report.hbs
# Upstream license files may include both trailing spaces and CRLF.
sed 's/[[:space:]]*$//' "$work/raw.html" > "$work/dependencies.html"
tr -d '\r' < Cargo.lock | git hash-object --stdin > "$work/cargo-lock.git-hash"
mv "$work/dependencies.html" "$work/cargo-lock.git-hash" licenses/
