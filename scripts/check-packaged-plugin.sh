#!/bin/sh
set -eu

directory=${1:?Usage: check-packaged-plugin.sh BINARY_DIRECTORY}
directory=$(CDPATH= cd -- "$directory" && pwd)
# Cargo on Windows needs the native form of an MSYS path passed through the environment.
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) directory=$(cygpath -aw "$directory") ;;
esac
export NERUVIK_QA_PACKAGED_BIN_DIR="$directory"
cd "$(dirname "$0")/.."
cargo test --locked -p neruvik-http-script --test process -- packaged_script_worker --ignored --exact
python=python3
if ! command -v "$python" >/dev/null 2>&1; then
    python=python
fi
"$python" - "$directory" <<'PY'
import json
from pathlib import Path
from runpy import run_path
import sys

directory = Path(sys.argv[1])
manifests = directory
if directory.name == "MacOS" and directory.parent.name == "Contents" and directory.parent.parent.suffix == ".app":
    manifests = directory.parent / "Resources"
for path in (
    directory / "neruvik-elastic",
    directory / "neruvik-elastic.exe",
    directory / "neruvik-elastic.json",
    manifests / "neruvik-elastic.json",
):
    assert not path.exists(), f"Elasticsearch unexpectedly bundled: {path}"
exercise = run_path("scripts/check-plugin-examples.py")["exercise"]
for name, plugin_id, capability in (
    ("neruvik-http-client", "neruvik.http", "neruvik.http.v1"),
    ("neruvik-framework", "neruvik.framework", "neruvik.framework.v1"),
    ("neruvik-watch", "neruvik.watch", "neruvik.watch.v1"),
    ("neruvik-debugger", "neruvik.debugger", "neruvik.debugger.v1"),
    ("neruvik-docker", "neruvik.docker", "neruvik.run-targets.v1"),
    ("neruvik-docker-compose", "neruvik.docker-compose", "neruvik.run-targets.v1"),
    ("neruvik-ssh", "neruvik.ssh", "neruvik.run-targets.v1"),
    ("neruvik-wsl", "neruvik.wsl", "neruvik.run-targets.v1"),
    ("neruvik-debug-go", "neruvik.debug-go", "neruvik.debuggers.v1"),
    ("neruvik-debug-python", "neruvik.debug-python", "neruvik.debuggers.v1"),
    ("neruvik-debug-rust", "neruvik.debug-rust", "neruvik.debuggers.v1"),
    ("neruvik-debug-php", "neruvik.debug-php", "neruvik.debuggers.v1"),
    ("neruvik-sqlite", "neruvik.database.sqlite", "neruvik.database.v1"),
    ("neruvik-postgres", "neruvik.database.postgres", "neruvik.database.v1"),
    ("neruvik-mysql", "neruvik.database.mysql", "neruvik.database.v1"),
):
    manifest = json.loads((manifests / f"{name}.json").read_text(encoding="utf-8"))
    identity = {"id": plugin_id, "protocol_version": 1, "capabilities": [capability]}
    assert all(manifest[key] == value for key, value in identity.items()), manifest
    assert exercise(directory, name, identity, []) == []
    print(f"Verified {name} launch and shutdown")
PY
