#!/bin/sh
# Copy egui's TextEdit into crates/editor/src/text_edit/upstream and apply Neruvik's changes.
#
# Usage: sh scripts/vendor-text-edit.sh [--check]
#
# The egui version comes from Cargo.lock. To update: bump egui in Cargo.toml,
# run `cargo update -p egui`, run this script and fix scripts/text_edit.patch
# where it no longer applies. --check regenerates into a temporary directory and
# fails when crates/editor/src/text_edit/upstream differs, so the copy is never edited by hand.
# Check crates/editor/src/text_edit/LICENSE-egui-MIT against the matching upstream egui tag
# when updating egui.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
check=false
if [ "${1:-}" = "--check" ]; then
    check=true
fi

version=$(awk '/^name = "egui"$/ { getline; gsub(/"/, "", $3); print $3; exit }' "$root/Cargo.lock")
if [ -z "$version" ]; then
    echo "egui is missing from Cargo.lock" >&2
    exit 1
fi
cargo fetch --locked --manifest-path "$root/Cargo.toml" >/dev/null
source=""
for candidate in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/egui-"$version"/src; do
    if [ -d "$candidate/widgets/text_edit" ]; then
        source=$candidate
    fi
done
if [ -z "$source" ]; then
    echo "egui $version sources not found in the Cargo registry" >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/crates/editor/src/text_edit/upstream"
# visuals.rs is copied for paint_ime_preedit_text_visuals, which egui keeps private.
for entry in widgets/text_edit/builder.rs widgets/text_edit/output.rs widgets/text_edit/state.rs text_selection/visuals.rs; do
    file=$(basename "$entry")
    {
        printf '// Copied from egui %s, src/%s, by scripts/vendor-text-edit.sh.\n' "$version" "$entry"
        printf '// License: ../LICENSE-egui-MIT.\n'
        printf '// Do not edit by hand: Neruvik changes live in scripts/text_edit.patch.\n\n'
        # Paths inside egui become paths through its public API.
        sed -E \
            -e 's/use crate::\{/use egui::{/g' \
            -e 's/alloc::sync::Arc/std::sync::Arc/g' \
            -e '/^ *text_edit::state::TextEditCursorPurpose,$/d' \
            -e 's/^use super::\{TextEditOutput, TextEditState\};/use super::{TextEditOutput, TextEditState, state::TextEditCursorPurpose};/' \
            -e 's/text_selection::visuals::paint_ime_preedit_text_visuals/super::visuals::paint_ime_preedit_text_visuals/' \
            -e 's/^use super::CCursorRange;/use egui::text_selection::CCursorRange;/' \
            -e 's/crate::([A-Za-z])/egui::\1/g' \
            -e 's/^use (emath|epaint)::/use egui::\1::/' \
            -e '/^    .*, epaint,$/ s/, epaint,$/,/' \
            -e '/^    epaint,$/d' \
            -e 's/(^|[^:A-Za-z_])(emath|epaint)::/\1egui::\2::/g' \
            -e 's/(^|[^:A-Za-z_])accesskit::/\1egui::accesskit::/g' \
            -e '/^ *#\[cfg\(feature = "accesskit"\)\]$/d' \
            -e '/^ *#\[cfg_attr\(feature = "serde", .*\)\]$/d' \
            "$source/$entry"
    } >"$work/crates/editor/src/text_edit/upstream/$file"
done
(cd "$work" && patch -s -p1 --no-backup-if-mismatch <"$root/scripts/text_edit.patch")

if $check; then
    if ! diff -r -u "$root/crates/editor/src/text_edit/upstream" "$work/crates/editor/src/text_edit/upstream"; then
        echo "crates/editor/src/text_edit/upstream differs from egui $version with scripts/text_edit.patch" >&2
        exit 1
    fi
    echo "crates/editor/src/text_edit/upstream matches egui $version with scripts/text_edit.patch"
else
    rm -rf "$root/crates/editor/src/text_edit/upstream"
    cp -R "$work/crates/editor/src/text_edit/upstream" "$root/crates/editor/src/text_edit/upstream"
    echo "Copied TextEdit from egui $version"
fi
