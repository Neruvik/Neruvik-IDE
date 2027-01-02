#!/bin/sh
set -eu

directory=${1:?Usage: stage-optional-plugins.sh BINARY_DIRECTORY}
script_directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

stage() (
    basename=$1
    crate=$2
    id=$3
    name=$4
    capability=$5
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$script_directory/../crates/$crate/Cargo.toml")
    case "$version" in
        ''|*[!0-9A-Za-z.+-]*) echo "Invalid version for $basename" >&2; exit 1 ;;
    esac
    executable=$basename
    case "$(uname -s)" in
        MINGW*|MSYS*|CYGWIN*) executable="$basename.exe" ;;
        *) if [ ! -f "$directory/$executable" ]; then executable="$basename.exe"; fi ;;
    esac
    if [ ! -f "$directory/$executable" ]; then
        echo "Missing native plugin $executable in $directory" >&2
        exit 1
    fi
    manifest=$(mktemp "$directory/.$basename.XXXXXX")
    trap 'rm -f "$manifest"' EXIT
    cat > "$manifest" <<EOF_MANIFEST
{
  "id": "$id",
  "name": "$name",
  "version": "$version",
  "protocol_version": 1,
  "capabilities": ["$capability"],
  "executable": "$executable"
}
EOF_MANIFEST
    chmod 644 "$manifest"
    mv -f "$manifest" "$directory/$basename.json"
)

stage neruvik-http-client http neruvik.http "HTTP Client" neruvik.http.v1
stage neruvik-sqlite database neruvik.database.sqlite SQLite neruvik.database.v1
stage neruvik-postgres database neruvik.database.postgres PostgreSQL neruvik.database.v1
stage neruvik-mysql database neruvik.database.mysql MySQL neruvik.database.v1
stage neruvik-framework framework neruvik.framework "Framework Integration" neruvik.framework.v1
stage neruvik-watch watch neruvik.watch "File Watcher" neruvik.watch.v1
stage neruvik-debugger debugger neruvik.debugger "Debugger" neruvik.debugger.v1
stage neruvik-docker docker neruvik.docker Docker neruvik.run-targets.v1
stage neruvik-docker-compose docker neruvik.docker-compose "Docker Compose" neruvik.run-targets.v1
stage neruvik-ssh ssh neruvik.ssh SSH neruvik.run-targets.v1
stage neruvik-wsl wsl neruvik.wsl WSL neruvik.run-targets.v1
stage neruvik-debug-go debug-go neruvik.debug-go "Go debugger" neruvik.debuggers.v1
stage neruvik-debug-python debug-python neruvik.debug-python "Python debugger" neruvik.debuggers.v1
stage neruvik-debug-rust debug-rust neruvik.debug-rust "Rust debugger" neruvik.debuggers.v1
stage neruvik-debug-php debug-php neruvik.debug-php "PHP debugger" neruvik.debuggers.v1
