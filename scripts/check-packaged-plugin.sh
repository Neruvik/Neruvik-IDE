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
cargo test --locked -p neruvik-elastic --test worker -- packaged_worker_lifecycle --ignored --exact
cargo test --locked -p neruvik-http-script --test process -- packaged_script_worker --ignored --exact
