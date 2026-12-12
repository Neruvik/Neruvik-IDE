#!/bin/sh
# Installs the language servers Neruvik uses into ~/.local/share/neruvik/tools.
#
#   sh scripts/install-language-tools.sh [--check] [group ...]
#
# Groups: rust go ts web vue svelte php. Without groups every group is processed.
# Each group is checked first (programs and minimum versions) and installed on its own, so
# one failure does not stop the others. --check reports what is installed and installs nothing.
#
# Exit status: non-zero if a group failed to install. A group skipped for an unmet requirement
# is reported as skipped and keeps exit status 0 in a default run, so a machine without PHP
# still gets everything else; it is non-zero when you named that group or used --check, which
# is also non-zero when a server is missing.
set -eu

# Versions and minimums come from language-tools.versions, next to this script.
case $0 in
*/*) here=${0%/*} ;;
*) here=. ;;
esac
versions="$here/language-tools.versions"
if [ ! -r "$versions" ]; then
    printf 'Missing %s. The installer needs it next to the script, so run it from a Neruvik checkout.\n' \
        "$versions" >&2
    exit 2
fi
# shellcheck disable=SC1090 # the file holds plain NAME=value lines
. "$versions"

all_groups="rust go ts web vue svelte php"
tools="$HOME/.local/share/neruvik/tools"
bin="$tools/bin"
script="sh scripts/install-language-tools.sh"

phpactor_download=
summary=
n_failed=0
n_unmet=0
n_missing=0
n_total=0
index=0
npm_prepared=0
p_checked=
p_required=
p_found=
p_next=
fail_detail=

cleanup() {
    if [ -n "$phpactor_download" ]; then
        rm -f "$phpactor_download"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

usage() {
    printf 'Usage: %s [--check] [group ...]\nGroups: %s\n' "$script" "$all_groups"
}

# The numeric part of a version string: go1.26.10-X:nodwarf5 -> 1.26.10, v22.22.2 -> 22.22.2.
ver_of() {
    printf '%s\n' "$1" | sed -n 's/^[^0-9]*\([0-9][0-9]*\(\.[0-9][0-9]*\)*\).*$/\1/p'
}

# The version for a message: the numeric part, or the raw text when it cannot be read.
show_version() {
    shown=$(ver_of "$1")
    if [ -n "$shown" ]; then
        printf '%s' "$shown"
    elif [ -n "$1" ]; then
        printf 'unreadable version "%s"' "$1"
    else
        printf 'no version reported'
    fi
}

# Succeeds when version $1 is at least $2. A version that cannot be read is never enough.
version_ge() {
    have=$(ver_of "$1")
    want=$(ver_of "$2")
    if [ -z "$have" ] || [ -z "$want" ]; then
        return 1
    fi
    awk -v a="$have" -v b="$want" 'BEGIN {
        na = split(a, x, "."); nb = split(b, y, ".")
        n = (na > nb) ? na : nb
        for (i = 1; i <= n; i++) {
            xi = (i <= na) ? x[i] + 0 : 0
            yi = (i <= nb) ? y[i] + 0 : 0
            if (xi != yi) { exit (xi > yi) ? 0 : 1 }
        }
        exit 0
    }'
}

# Record why a check failed: what was checked, what it needs, what was found, what to do.
unmet() {
    p_checked=$1
    p_required=$2
    p_found=$3
    p_next=$4
    return 1
}

# GROUP VERDICT CHECKED REQUIRED FOUND NEXT, on standard error.
explain() {
    printf '%s: %s\n  checked:  %s\n  required: %s\n  found:    %s\n  next:     %s\n' \
        "$1" "$2" "$3" "$4" "$5" "$6" >&2
}

need_program() {
    if command -v "$1" >/dev/null 2>&1; then
        return 0
    fi
    unmet "$1 on PATH" "$1" "not found" "$2"
}

need_rust() {
    need_program rustup "install rustup: https://rustup.rs"
}

need_go() {
    need_program go "install Go $GO_MIN or newer: https://go.dev/dl/" || return 1
    # The installed Go's own version. GOTOOLCHAIN=local keeps this probe from downloading a toolchain
    # when the current directory has a go.mod that asks for a newer one.
    found=$(GOTOOLCHAIN=local go version | awk '{print $3}')
    if ! version_ge "$found" "$GO_AUTO_MIN"; then
        unmet "Go version" "Go $GO_AUTO_MIN or newer" "$(show_version "$found")" \
            "update Go: https://go.dev/dl/"
        return 1
    fi
    toolchain=$(go env GOTOOLCHAIN 2>/dev/null) || toolchain=local
    case $toolchain in
    auto | *+auto) return 0 ;;
    esac
    if version_ge "$found" "$GO_MIN"; then
        return 0
    fi
    unmet "Go version, with GOTOOLCHAIN=$toolchain" \
        "Go $GO_MIN or newer (gopls $GOPLS_VERSION)" "$(show_version "$found")" \
        "update Go from https://go.dev/dl/, or run 'go env -w GOTOOLCHAIN=auto' to let Go fetch a newer toolchain"
}

need_node() {
    need_program node "install Node.js: https://nodejs.org/ or your package manager" || return 1
    need_program npm "install npm together with Node.js: https://nodejs.org/"
}

need_ts() {
    need_node || return 1
    found=$(node --version 2>/dev/null) || found=
    if version_ge "$found" "$NODE_MIN"; then
        return 0
    fi
    unmet "Node.js version" "Node.js $NODE_MIN or newer (typescript-language-server $TSLS_VERSION)" \
        "$(show_version "$found")" \
        "install a newer Node.js from https://nodejs.org/ or with nvm, then rerun this script"
}

need_web() { need_node; }
need_vue() { need_node; }
need_svelte() { need_node; }

need_php() {
    need_program php "install PHP CLI $PHP_MIN or newer with mbstring, posix, tokenizer and phar" || return 1
    need_program curl "install curl with your package manager" || return 1
    found=$(php -r 'echo PHP_VERSION;' 2>/dev/null) || found=
    if ! version_ge "$found" "$PHP_MIN"; then
        unmet "PHP version" "PHP $PHP_MIN or newer" "$(show_version "$found")" \
            "install PHP CLI $PHP_MIN or newer, see the PHP setup section of README.md"
        return 1
    fi
    # shellcheck disable=SC2016 # $e is a PHP variable
    if ! missing=$(php -r 'foreach (["mbstring", "posix", "tokenizer", "phar"] as $e) { if (!extension_loaded($e)) { echo $e, " "; } }' 2>/dev/null); then
        unmet "PHP extensions" "mbstring, posix, tokenizer and phar" "could not check them: php -r failed" \
            "run php -r 'echo 1;' to see why PHP fails, then see the PHP setup section of README.md"
        return 1
    fi
    if [ -z "$missing" ]; then
        return 0
    fi
    unmet "PHP extensions" "mbstring, posix, tokenizer and phar" "missing: ${missing% }" \
        "install the missing PHP extensions, see the PHP setup section of README.md"
}

link_tool() {
    path=$(command -v "$1") || return 0
    if [ "$path" != "$bin/$1" ]; then
        ln -sf "$path" "$bin/$1"
    fi
}

install_rust() {
    rustup component add rust-analyzer rust-src || return 1
}

install_go() {
    GOBIN="$bin" go install "golang.org/x/tools/gopls@$GOPLS_VERSION" || return 1
}

# Install npm packages into the managed prefix.
npm_install() {
    if [ "$npm_prepared" -eq 0 ]; then
        # Remove the previous PHP server from the managed npm manifest on upgrades.
        if [ -f "$tools/package.json" ]; then
            npm pkg delete --prefix "$tools" dependencies.intelephense || return 1
        fi
        npm_prepared=1
    fi
    npm install --prefix "$tools" --no-fund --no-audit --save-exact "$@" || return 1
}

install_ts() {
    npm_install "typescript@$TYPESCRIPT_VERSION" "typescript-language-server@$TSLS_VERSION" || return 1
}

install_web() {
    npm_install vscode-langservers-extracted || return 1
}

install_vue() {
    npm_install "typescript@$TYPESCRIPT_VERSION" @vue/language-server || return 1
}

install_svelte() {
    npm_install svelte-language-server || return 1
}

install_php() {
    phpactor_download=$(mktemp "$bin/.phpactor.XXXXXX") || return 1
    curl -fsSL "https://github.com/phpactor/phpactor/releases/download/$PHPACTOR_VERSION/phpactor.phar" \
        -o "$phpactor_download" || return 1
    # shellcheck disable=SC2016 # $argv is a PHP variable
    actual=$(php -r 'echo hash_file("sha256", $argv[1]);' "$phpactor_download") || return 1
    if [ "$actual" != "$PHPACTOR_SHA256" ]; then
        fail_detail="the Phpactor download has SHA-256 $actual"
        return 1
    fi
    php "$phpactor_download" --version || return 1
    chmod 755 "$phpactor_download" || return 1
    mv -f "$phpactor_download" "$bin/phpactor" || return 1
    phpactor_download=
}

# The executables whose presence means a group is ready.
group_bins() {
    case $1 in
    rust) printf 'rust-analyzer' ;;
    go) printf 'gopls' ;;
    ts) printf 'typescript-language-server' ;;
    web) printf 'vscode-html-language-server vscode-css-language-server vscode-json-language-server' ;;
    vue) printf 'vue-language-server' ;;
    svelte) printf 'svelteserver' ;;
    php) printf 'phpactor' ;;
    esac
}

# Print the first copy of a tool: on PATH, where the IDE looks first, then in the managed directory
# and ~/.local/bin. Creates nothing.
tool_path() {
    if command -v "$1" 2>/dev/null; then
        return 0
    fi
    for dir in "$bin" "$tools/node_modules/.bin" "$HOME/.local/bin"; do
        if [ -x "$dir/$1" ]; then
            printf '%s\n' "$dir/$1"
            return 0
        fi
    done
    return 1
}

have_tool() {
    tool_path "$1" >/dev/null
}

group_ready() {
    # ~/.cargo/bin/rust-analyzer is a rustup proxy that exists even without the component and fails
    # when run, while a standalone rust-analyzer runs. Run the copy the IDE would find.
    if [ "$1" = rust ]; then
        exe=$(tool_path rust-analyzer) || return 1
        "$exe" --version >/dev/null 2>&1
        return
    fi
    for name in $(group_bins "$1"); do
        have_tool "$name" || return 1
    done
}

# What a group installs, for the progress lines.
group_desc() {
    case $1 in
    rust) printf 'rust-analyzer and rust-src (rustup)' ;;
    go) printf 'gopls %s (go install)' "$GOPLS_VERSION" ;;
    ts) printf 'typescript %s and typescript-language-server %s (npm)' "$TYPESCRIPT_VERSION" "$TSLS_VERSION" ;;
    web) printf 'vscode-langservers-extracted (npm)' ;;
    vue) printf '@vue/language-server (npm)' ;;
    svelte) printf 'svelte-language-server (npm)' ;;
    php) printf 'Phpactor %s (download with SHA-256 check)' "$PHPACTOR_VERSION" ;;
    esac
}

# A progress line: [position/total] group: text, after a blank line.
progress() {
    printf '\n[%s/%s] %s: %s\n' "$index" "$n_total" "$1" "$2"
}

# Record a group's outcome for the summary.
record() {
    summary="$summary$1|$2|$3
"
}

print_summary() {
    printf '\n%-8s %-10s %s\n' group status details
    while IFS='|' read -r g s d; do
        if [ -z "$g" ]; then
            continue
        fi
        printf '%-8s %-10s %s\n' "$g" "$s" "$d"
    done <<EOF
$summary
EOF
}

run_check() {
    for g in $selected; do
        detail=
        if ! "need_$g"; then
            detail="cannot be installed here: needs $p_required, found $p_found"
            n_unmet=$((n_unmet + 1))
        fi
        if group_ready "$g"; then
            record "$g" available "$detail"
        else
            record "$g" missing "$detail"
            n_missing=$((n_missing + 1))
        fi
    done
    print_summary
    if [ "$n_missing" -gt 0 ]; then
        printf '\nInstall what is missing with: %s [group ...]\n' "$script"
    fi
    if [ "$n_missing" -gt 0 ] || [ "$n_unmet" -gt 0 ]; then
        exit 1
    fi
}

run_install() {
    mkdir -p "$bin"
    # Links are refreshed only where they belong: node for the npm groups, codex in a full run, so
    # a named group such as go or php never changes tools it does not install.
    case " $selected " in
    *" ts "* | *" web "* | *" vue "* | *" svelte "*) link_tool node ;;
    esac
    if [ -z "$named" ]; then
        link_tool codex
    fi
    for g in $selected; do
        n_total=$((n_total + 1))
    done
    for g in $selected; do
        index=$((index + 1))
        progress "$g" "$(group_desc "$g")"
        if ! "need_$g"; then
            explain "$g" skipped "$p_checked" "$p_required" "$p_found" "$p_next"
            progress "$g" skipped
            record "$g" skipped "needs $p_required, found $p_found"
            n_unmet=$((n_unmet + 1))
            continue
        fi
        fail_detail=
        if "install_$g"; then
            progress "$g" installed
            record "$g" installed ""
        else
            explain "$g" failed "installation of the $g tools" "every command succeeds" \
                "${fail_detail:-a command failed, see its output above}" \
                "fix the error above, then run: $script $g"
            progress "$g" failed
            record "$g" failed "${fail_detail:-a command failed}"
            n_failed=$((n_failed + 1))
        fi
    done
    print_summary
    if [ "$n_failed" -gt 0 ] || [ "$n_unmet" -gt 0 ]; then
        printf '\nRerun a group with: %s <group>\n' "$script"
    fi
    if [ "$n_failed" -gt 0 ]; then
        exit 1
    fi
    if [ "$n_unmet" -gt 0 ] && [ -n "$named" ]; then
        exit 1
    fi
}

check=0
named=
for arg in "$@"; do
    case $arg in
    --check) check=1 ;;
    -h | --help)
        usage
        exit 0
        ;;
    rust | go | ts | web | vue | svelte | php) named="$named $arg" ;;
    *)
        printf 'Unknown group or option: %s\n' "$arg" >&2
        usage >&2
        exit 2
        ;;
    esac
done

selected=
for g in $all_groups; do
    case " $named " in
    *" $g "*) selected="$selected $g" ;;
    *) if [ -z "$named" ]; then selected="$selected $g"; fi ;;
    esac
done

if [ "$check" -eq 1 ]; then
    run_check
else
    run_install
fi
