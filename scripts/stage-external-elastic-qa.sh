#!/bin/sh
set -eu

revision=${NERUVIK_ELASTIC_PLUGIN_REVISION:-}
if [ -z "$revision" ]; then
    echo "Elasticsearch QA artifacts are not configured"
    exit 0
fi
case "$revision" in
    *[!0-9a-f]*) echo "Expected a full Elasticsearch plugin commit hash" >&2; exit 1 ;;
esac
test "${#revision}" -eq 40

work="$PWD/target/external-elastic"
mkdir -p "$work"
git init -q "$work/source"
git -C "$work/source" fetch --quiet --depth=1 https://github.com/Neruvik/elasticsearch-plugin.git "$revision"
git -C "$work/source" checkout --quiet --detach FETCH_HEAD
CARGO_TARGET_DIR="$work/build" cargo build --locked --manifest-path "$work/source/Cargo.toml"
sh "$work/source/scripts/stage-worker.sh" "$work/build/debug"
executable="$work/build/debug/neruvik-elastic"
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) executable="$executable.exe" ;;
esac
python=python3
if ! command -v "$python" >/dev/null 2>&1; then
    python=python
fi
"$python" "$work/source/scripts/package-marketplace.py" "$executable" "$work/catalog"

case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) work=$(cygpath -aw "$work") ;;
esac
{
    printf 'NERUVIK_QA_ELASTIC_PLUGIN_DIR=%s\n' "$work/build/debug"
    printf 'NERUVIK_QA_ELASTIC_CATALOG=%s\n' "$work/catalog"
} >> "${GITHUB_ENV:?Run this script as part of GitHub Actions}"
