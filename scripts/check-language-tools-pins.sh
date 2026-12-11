#!/bin/sh
# Checks that the versions pinned in scripts/language-tools.versions need no more than the
# minimums declared there: the Go version the pinned gopls requires must not exceed GO_MIN, and
# the Node.js version the pinned typescript-language-server requires must not exceed NODE_MIN.
#
#   sh scripts/check-language-tools-pins.sh [path/to/language-tools.versions]
#
# Needs curl and npm and network access. The requirements of a published version never change,
# so the answer only changes when someone edits a pin or a minimum. Set GO_PROXY to use another
# Go module proxy than https://proxy.golang.org.
set -eu

case $0 in
*/*) here=${0%/*} ;;
*) here=. ;;
esac
installer=$here/install-language-tools.sh
versions=${1:-$here/language-tools.versions}
proxy=${GO_PROXY:-https://proxy.golang.org}

# Reuse the installer's own version comparison.
eval "$(sed -n '/^ver_of() {/,/^}/p;/^version_ge() {/,/^}/p' "$installer")"

# The value of NAME=value in the versions file, which must appear on exactly one line.
const() {
    count=$(grep -c "^$1=" "$versions") || count=0
    if [ "$count" -ne 1 ]; then
        printf 'Expected exactly one %s=value line in %s, found %s\n' "$1" "$versions" "$count" >&2
        exit 2
    fi
    sed -n "s/^$1=//p" "$versions"
}

go_min=$(const GO_MIN)
node_min=$(const NODE_MIN)
gopls=$(const GOPLS_VERSION)
tsls=$(const TSLS_VERSION)
failed=0

if mod=$(curl -fsS "$proxy/golang.org/x/tools/gopls/@v/$gopls.mod"); then
    go_req=$(printf '%s\n' "$mod" | sed -n 's/^go \([0-9][0-9.]*\).*$/\1/p')
    if [ -z "$go_req" ]; then
        printf 'Could not read the Go version required by gopls %s from %s\n' "$gopls" "$proxy" >&2
        failed=1
    elif version_ge "$go_min" "$go_req"; then
        printf 'ok: gopls %s requires Go %s, GO_MIN is %s\n' "$gopls" "$go_req" "$go_min"
    else
        printf 'gopls %s requires Go %s, but GO_MIN in %s is %s.\nRaise GO_MIN to %s, or pin an older gopls.\n' \
            "$gopls" "$go_req" "$versions" "$go_min" "$go_req" >&2
        failed=1
    fi
else
    printf 'Could not look up gopls %s on %s.\n' "$gopls" "$proxy" >&2
    failed=1
fi

if engines=$(npm view "typescript-language-server@$tsls" engines.node); then
    node_req=$(printf '%s\n' "$engines" | sed -n 's/^[^0-9]*>=\([0-9][0-9.]*\).*$/\1/p')
    if [ -z "$engines" ]; then
        printf 'ok: typescript-language-server %s declares no Node.js requirement\n' "$tsls"
    elif [ -z "$node_req" ]; then
        printf 'Could not read the Node.js requirement "%s" of typescript-language-server %s\n' \
            "$engines" "$tsls" >&2
        failed=1
    elif version_ge "$node_min" "$node_req"; then
        printf 'ok: typescript-language-server %s requires Node.js %s, NODE_MIN is %s\n' \
            "$tsls" "$node_req" "$node_min"
    else
        printf 'typescript-language-server %s requires Node.js %s, but NODE_MIN in %s is %s.\nRaise NODE_MIN to %s, or pin an older typescript-language-server.\n' \
            "$tsls" "$node_req" "$versions" "$node_min" "$node_req" >&2
        failed=1
    fi
else
    printf 'Could not look up typescript-language-server %s with npm.\n' "$tsls" >&2
    failed=1
fi

exit "$failed"
