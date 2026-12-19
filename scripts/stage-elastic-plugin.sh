#!/bin/sh
set -eu

directory=${1:?Usage: stage-elastic-plugin.sh BINARY_DIRECTORY}
script_directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$script_directory/../crates/elastic/Cargo.toml")
case "$version" in
    ''|*[!0-9A-Za-z.+-]*) echo "Invalid Elasticsearch plugin version" >&2; exit 1 ;;
esac
# MSYS can resolve an extensionless filename to an existing .exe. Select the
# Windows launcher explicitly so the manifest records the actual filename.
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) executable=neruvik-elastic.exe ;;
    *)
        executable=neruvik-elastic
        if [ ! -f "$directory/$executable" ]; then
            executable=neruvik-elastic.exe
        fi
        ;;
esac
if [ ! -f "$directory/$executable" ]; then
    echo "Missing Elasticsearch worker in $directory" >&2
    exit 1
fi

manifest=$(mktemp "$directory/.neruvik-elastic.XXXXXX")
trap 'rm -f "$manifest"' EXIT
cat > "$manifest" <<EOF_MANIFEST
{
  "id": "neruvik.elasticsearch",
  "name": "Elasticsearch",
  "version": "$version",
  "protocol_version": 1,
  "capabilities": ["elasticsearch/execute","neruvik.ui.v1","neruvik.elastic-workspace.v1"],
  "executable": "$executable"
}
EOF_MANIFEST
chmod 644 "$manifest"
mv -f "$manifest" "$directory/neruvik-elastic.json"
printf 'Staged Elasticsearch plugin %s (%s) in %s\n' "$version" "$executable" "$directory"
