#!/bin/sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
destination=${1:?Pass the destination for release license files.}

lock_hash=$(tr -d '\r' < "$root/Cargo.lock" | git hash-object --stdin)
if [ "$lock_hash" != "$(cat "$root/licenses/cargo-lock.git-hash")" ]; then
    echo "The dependency licenses are out of date. Run sh scripts/update-license-report.sh after reviewing the dependency changes." >&2
    exit 1
fi

mkdir -p "$destination"
cp "$root/LICENSE" "$destination/Neruvik-MIT.txt"
cp "$root/crates/editor/src/text_edit/LICENSE-egui-MIT" "$destination/egui-MIT.txt"
cp "$root/licenses/NOTICE.md" "$root/licenses/dependencies.html" "$root/licenses/additional-notices.txt" "$destination/"
sysroot=$(rustc --print sysroot | tr -d '\r')
cp "$sysroot/share/doc/rust/COPYRIGHT-library.html" "$destination/Rust-COPYRIGHT-library.html"
