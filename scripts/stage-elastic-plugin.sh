#!/bin/sh
set -eu

directory=${1:?Usage: stage-elastic-plugin.sh BINARY_DIRECTORY}
script_directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$script_directory/../crates/elastic/Cargo.toml")
case "$version" in
    ''|*[!0-9A-Za-z.+-]*) echo "Invalid Elasticsearch plugin version" >&2; exit 1 ;;
esac
executable=neruvik-elastic
if [ ! -f "$directory/$executable" ]; then
    executable=neruvik-elastic.exe
fi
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
  "capabilities": ["elasticsearch/execute"],
  "executable": "$executable"
}
EOF_MANIFEST
chmod 644 "$manifest"
mv -f "$manifest" "$directory/neruvik-elastic.json"
