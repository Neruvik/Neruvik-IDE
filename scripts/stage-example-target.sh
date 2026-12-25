#!/bin/sh
# Puts the SDK example with run targets where tests and QA scenarios look for it. It is not part of
# any package: packages are staged by stage-optional-plugins.sh.
set -eu

directory=${1:?Usage: stage-example-target.sh BINARY_DIRECTORY}
basename=neruvik-example-target
suffix=
if [ ! -f "$directory/examples/run-target" ]; then suffix=.exe; fi
if [ ! -f "$directory/examples/run-target$suffix" ]; then
    echo "Build it first: cargo build -p neruvik-plugin-sdk --example run-target" >&2
    exit 1
fi
# A new file, so that a running copy does not stop it.
executable=$(mktemp "$directory/.$basename.XXXXXX")
manifest=$(mktemp "$directory/.$basename.XXXXXX")
trap 'rm -f "$executable" "$manifest"' EXIT
cp "$directory/examples/run-target$suffix" "$executable"
chmod 755 "$executable"
cat > "$manifest" <<EOF_MANIFEST
{
  "id": "example.run-target",
  "name": "Example targets",
  "version": "0.1.0",
  "protocol_version": 1,
  "capabilities": ["neruvik.run-targets.v1"],
  "executable": "$basename$suffix"
}
EOF_MANIFEST
chmod 644 "$manifest"
mv -f "$executable" "$directory/$basename$suffix"
mv -f "$manifest" "$directory/$basename.json"
