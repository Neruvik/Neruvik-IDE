#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
tree=$(cargo tree --locked --no-default-features --features minimal --prefix none --edges normal,build)
if printf '%s\n' "$tree" | grep -E '^(neruvik-elastic|neruvik-http-script|wgpu|mysql|tokio-postgres|rusqlite|libsqlite3-sys|rquickjs(-sys)?|sxd-xpath) '; then
    echo "Disabled dependencies found in the minimal build" >&2
    exit 1
fi
