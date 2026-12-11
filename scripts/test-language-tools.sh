#!/bin/sh
# Tests for scripts/install-language-tools.sh. They need no network and no real toolchains.
#
#   sh scripts/test-language-tools.sh
#   SHELL_UNDER_TEST=dash sh scripts/test-language-tools.sh
#
# Every case runs the installer in a temporary HOME with a PATH that holds only stub programs
# (go, node, npm, rustup, php, curl; each logs its arguments) and symlinks to the few utilities
# the installer needs, so a real go or node on this machine can never be found by accident.
# Versions and minimums are never written out here: they come from scripts/language-tools.versions,
# so raising a pin does not break unrelated cases. Values that must be below or above a minimum are
# derived from it.
#
# Stub behavior is set per case through STUB_* variables in $env_extra:
#   STUB_GO_VERSION, STUB_GOTOOLCHAIN, STUB_NODE_VERSION, STUB_PHP_VERSION, STUB_PHP_MISSING,
#   STUB_PHAR_SHA, STUB_PHP_PROBE_FAIL, STUB_GO_MOD_GO and STUB_NPM_ENGINES (what the proxy and
#   `npm view` report for the pin check), and STUB_FAIL, a list of "program:argument" entries
#   that make the stub exit 1 when it is called with that argument.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
installer="$root/scripts/install-language-tools.sh"
sh_path=$(command -v "${SHELL_UNDER_TEST:-sh}") || {
    printf 'Shell not found: %s\n' "${SHELL_UNDER_TEST:-sh}" >&2
    exit 2
}
versions_file="$root/scripts/language-tools.versions"
# shellcheck disable=SC1090 # defines GO_MIN, NODE_MIN, GOPLS_VERSION and the other constants
. "$versions_file"

# Versions just below or above a minimum, so each case keeps its meaning when the file changes.
minor_below() { printf '%s\n' "$1" | awk -F. '{ printf "%s.%s.0\n", $1, $2 - 1 }'; }
minor_above() { printf '%s\n' "$1" | awk -F. '{ printf "%s.%s.0\n", $1, $2 + 1 }'; }
major_below() { printf '%s\n' "$1" | awk -F. '{ printf "%s.0.0\n", $1 - 1 }'; }
major_above() { printf '%s\n' "$1" | awk -F. '{ printf "%s.0.0\n", $1 + 1 }'; }
go_below=$(minor_below "$GO_MIN")
go_above=$(minor_above "$GO_MIN")
go_before_switching=$(minor_below "$GO_AUTO_MIN")
node_below=$(major_below "$NODE_MIN")
node_above=$(major_above "$NODE_MIN")
php_below=$(minor_below "$PHP_MIN")

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

mkdir "$work/utils"
for u in awk sed grep mkdir ln mktemp chmod mv rm cat; do
    ln -s "$(command -v "$u")" "$work/utils/$u"
done

cat >"$work/stub" <<'EOF'
#!/bin/sh
name=${0##*/}
{
    printf '%s' "$name"
    for a in "$@"; do printf ' %s' "$a"; done
    printf '\n'
} >>"$STUB_LOG"
for a in "$@"; do
    case " ${STUB_FAIL:-} " in *" $name:$a "*) exit 1 ;; esac
done
case $name in
go)
    case $1 in
    version)
        printf 'go-version-env GOTOOLCHAIN=%s\n' "${GOTOOLCHAIN:-}" >>"$STUB_LOG"
        printf 'go version %s linux/amd64\n' "${STUB_GO_VERSION:-}"
        ;;
    env) printf '%s\n' "${STUB_GOTOOLCHAIN:-auto}" ;;
    install) : >"$GOBIN/gopls" ;;
    esac
    ;;
node) printf '%s\n' "${STUB_NODE_VERSION:-}" ;;
php)
    case ${2:-} in
    *PHP_VERSION*) printf '%s' "${STUB_PHP_VERSION:-}" ;;
    *extension_loaded*)
        if [ -n "${STUB_PHP_PROBE_FAIL:-}" ]; then exit 255; fi
        printf '%s' "${STUB_PHP_MISSING:-}"
        ;;
    *hash_file*) printf '%s' "${STUB_PHAR_SHA:-}" ;;
    esac
    ;;
curl)
    dest=
    while [ $# -gt 0 ]; do
        if [ "$1" = -o ]; then dest=$2; fi
        shift
    done
    if [ -n "$dest" ]; then
        : >"$dest"
    else
        printf 'module golang.org/x/tools/gopls\n\ngo %s\n' "${STUB_GO_MOD_GO:-}"
    fi
    ;;
npm)
    if [ "$1" = view ]; then
        default='>=20'
        printf '%s\n' "${STUB_NPM_ENGINES-$default}"
    fi
    ;;
esac
exit 0
EOF
chmod +x "$work/stub"

tests=0
fails=0
current=

fail() {
    fails=$((fails + 1))
    printf 'FAIL [%s]: %s\n' "$current" "$*" >&2
}

new_case() {
    tests=$((tests + 1))
    current=$1
    case_dir="$work/$1"
    home="$case_dir/home"
    tools="$home/.local/share/neruvik/tools"
    env_extra=
    mkdir -p "$case_dir/stubs" "$home"
    for t in go node npm rustup php curl; do
        ln -s "$work/stub" "$case_dir/stubs/$t"
    done
    : >"$case_dir/log"
}

without() { rm -f "$case_dir/stubs/$1"; }

run() {
    # shellcheck disable=SC2086 # $env_extra is a list of VAR=value words
    env -i HOME="$home" PATH="$case_dir/stubs:$work/utils" STUB_LOG="$case_dir/log" \
        STUB_GO_VERSION="go$GO_MIN-X:nodwarf5" STUB_NODE_VERSION="v$NODE_MIN" \
        STUB_PHP_VERSION="$PHP_MIN" STUB_PHAR_SHA="$PHPACTOR_SHA256" \
        $env_extra "$sh_path" "$installer" "$@" \
        >"$case_dir/out" 2>"$case_dir/err"
    status=$?
}

run_pins() {
    # shellcheck disable=SC2086 # $env_extra is a list of VAR=value words
    env -i HOME="$home" PATH="$case_dir/stubs:$work/utils" STUB_LOG="$case_dir/log" \
        STUB_GO_MOD_GO="$GO_MIN" STUB_NPM_ENGINES=">=$NODE_MIN" \
        $env_extra "$sh_path" "$root/scripts/check-language-tools-pins.sh" "$@" \
        >"$case_dir/out" 2>"$case_dir/err"
    status=$?
}

# The lines of file $1 that are not a comment, blank or plain NAME=value. Separate -e patterns:
# an empty alternative inside one ERE is not portable to the grep of macOS.
non_assignment_lines() {
    grep -v -E -e '^#' -e "^[A-Z][A-Z0-9_]*=[^ \"'\$]*\$" -e '^$' "$1"
    [ $? -le 1 ]
}

status_is() { [ "$status" -eq "$1" ] || fail "exit status $status, expected $1"; }
out_has() { grep -qF -- "$1" "$case_dir/out" || fail "stdout lacks: $1"; }
err_has() { grep -qF -- "$1" "$case_dir/err" || fail "stderr lacks: $1"; }
err_lacks() { ! grep -qF -- "$1" "$case_dir/err" || fail "stderr has: $1"; }
log_has() { grep -qF -- "$1" "$case_dir/log" || fail "no call matching: $1"; }
log_lacks() { ! grep -qF -- "$1" "$case_dir/log" || fail "unexpected call: $1"; }
exists() { [ -e "$1" ] || fail "missing: $1"; }
absent() { [ ! -e "$1" ] || fail "should not exist: $1"; }

# --- version helpers, taken from the installer itself -------------------------------------

eval "$(sed -n '/^ver_of() {/,/^}/p;/^version_ge() {/,/^}/p' "$installer")"

new_case version_ge
ge() { version_ge "$1" "$2" || fail "version_ge '$1' '$2' should hold"; }
lt() { ! version_ge "$1" "$2" || fail "version_ge '$1' '$2' should not hold"; }
ge 1.26.10 1.26.0
ge 1.26.0 1.26.0
ge 1.27 1.26.10
ge go1.26.10-X:nodwarf5 1.26.0
ge v22.22.2 22.22.2
ge 20 20.0.0
ge go1.26rc1 1.26
ge 1.10 1.9
lt 1.25.9 1.26.0
lt v22.22.1 22.22.2
lt 1.9 1.10
lt 18.19.1 20
lt garbage 1.0
lt "" 1.0
lt 1.0 garbage

new_case versions_lint_rejects_bad_lines
# shellcheck disable=SC2016 # the lines are test data and must not expand
for bad in 'GO_MIN="1.26.0"' "GO_MIN='1.26.0'" 'GO_MIN = 1.26.0' 'GO_MIN=$(echo 1)' 'GO_MIN=$X' \
    'export GO_MIN=1' 'go_min=1' 'GO_MIN'; do
    printf '# comment\n\nNODE_MIN=20\n%s\n' "$bad" >"$case_dir/bad.versions"
    flagged=$(non_assignment_lines "$case_dir/bad.versions")
    [ "$flagged" = "$bad" ] || fail "the line '$bad' should be the only one flagged, got '$flagged'"
done
printf '# comment\n\nNODE_MIN=20\nGO_MIN=1.26.0\n' >"$case_dir/good.versions"
[ -z "$(non_assignment_lines "$case_dir/good.versions")" ] || fail "a good file was flagged"

new_case constants
for name in GO_MIN GO_AUTO_MIN NODE_MIN PHP_MIN GOPLS_VERSION TSLS_VERSION TYPESCRIPT_VERSION \
    PHPACTOR_VERSION PHPACTOR_SHA256; do
    n=$(grep -c "^$name=[^ \"'\$]*\$" "$versions_file")
    [ "$n" -eq 1 ] || fail "$name must be one plain NAME=value line, found $n"
done
# Nothing but comments, blank lines and plain assignments: sh sources the file and PowerShell
# parses it line by line.
other=$(non_assignment_lines "$versions_file") || fail "could not read $versions_file"
[ -z "$other" ] || fail "language-tools.versions has lines that are not plain assignments: $other"
crlf=$(grep -c "$(printf '\r')" "$versions_file")
[ "$crlf" -eq 0 ] || fail "language-tools.versions must use LF line endings"

new_case versions_file_missing
cp "$installer" "$case_dir/install-copy.sh"
env -i HOME="$home" PATH="$case_dir/stubs:$work/utils" STUB_LOG="$case_dir/log" \
    "$sh_path" "$case_dir/install-copy.sh" >"$case_dir/out" 2>"$case_dir/err"
status=$?
status_is 2
err_has "language-tools.versions"
err_has "next to the script"
absent "$home/.local"

new_case run_from_scripts_directory
(
    cd "$root/scripts" &&
        env -i HOME="$home" PATH="$case_dir/stubs:$work/utils" STUB_LOG="$case_dir/log" \
            "$sh_path" install-language-tools.sh --check go >"$case_dir/out" 2>"$case_dir/err"
)
status=$?
status_is 1
out_has "go       missing"

# --- groups --------------------------------------------------------------------------------

new_case default_run
run
status_is 0
out_has "rust     installed"
out_has "php      installed"
log_has "rustup component add rust-analyzer rust-src"
log_has "go install golang.org/x/tools/gopls@$GOPLS_VERSION"
log_has "typescript@$TYPESCRIPT_VERSION typescript-language-server@$TSLS_VERSION"
log_has "vscode-langservers-extracted"
log_has "typescript@$TYPESCRIPT_VERSION @vue/language-server"
log_has "svelte-language-server"
log_has "https://github.com/phpactor/phpactor/releases/download/$PHPACTOR_VERSION/phpactor.phar"
exists "$tools/bin/gopls"
exists "$tools/bin/phpactor"
exists "$tools/bin/node"
out_has "[1/7] rust: rust-analyzer and rust-src (rustup)"
out_has "[1/7] rust: installed"
out_has "[2/7] go: gopls $GOPLS_VERSION (go install)"
out_has "[3/7] ts: typescript $TYPESCRIPT_VERSION and typescript-language-server $TSLS_VERSION (npm)"
out_has "[7/7] php: Phpactor $PHPACTOR_VERSION"
out_has "[7/7] php: installed"
log_lacks "audit report"
grep -q -- '--no-audit' "$case_dir/log" || fail "npm must run with --no-audit"
last_outcome=$(grep -n '^\[7/7\] php: installed' "$case_dir/out" | cut -d: -f1)
summary_line=$(grep -n '^group    status' "$case_dir/out" | cut -d: -f1)
[ "$last_outcome" -lt "$summary_line" ] || fail "the summary must come after the last outcome line"

new_case selected_groups
run go rust
status_is 0
log_has "go install"
log_has "rustup component add"
log_lacks "npm"
log_lacks "curl"
out_lacks_php=$(grep -c '^php' "$case_dir/out")
[ "$out_lacks_php" -eq 0 ] || fail "php must not be listed"

new_case unknown_group
run nope
status_is 2
err_has "Unknown group or option: nope"
err_has "rust go ts web vue svelte php"
absent "$home/.local"

# --- preflight -----------------------------------------------------------------------------

new_case go_local_too_old
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=local"
run
status_is 0
err_has "go: skipped"
err_has "checked:  Go version, with GOTOOLCHAIN=local"
err_has "required: Go $GO_MIN or newer (gopls $GOPLS_VERSION)"
err_has "found:    $go_below"
err_has "next:"
log_lacks "go install"
log_has "rustup component add"
log_has "typescript-language-server@$TSLS_VERSION"
out_has "go       skipped"
out_has "[2/7] go: gopls $GOPLS_VERSION (go install)"
out_has "[2/7] go: skipped"

new_case go_local_too_old_named
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=local"
run go
status_is 1
err_has "go: skipped"

new_case go_auto_old_but_toolchain_switching
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=auto"
run go
status_is 0
log_has "go install"

new_case go_auto_with_version_suffix
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=go$go_above+auto"
run go
status_is 0
log_has "go install"

new_case go_pinned_toolchain_too_old
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=go$go_below"
run go
status_is 1
err_has "required: Go $GO_MIN or newer"

new_case go_local_new_enough
env_extra="STUB_GO_VERSION=go$GO_MIN STUB_GOTOOLCHAIN=local"
run go
status_is 0
log_has "go install"

new_case go_version_probe_does_not_provision_toolchains
run --check go
log_has "go-version-env GOTOOLCHAIN=local"

new_case go_before_toolchain_switching
env_extra="STUB_GO_VERSION=go$go_before_switching STUB_GOTOOLCHAIN=auto"
run go
status_is 1
err_has "required: Go $GO_AUTO_MIN or newer"
err_has "found:    $go_before_switching"
log_lacks "go install"

new_case go_missing
without go
run
status_is 0
err_has "go: skipped"
err_has "found:    not found"
err_has "https://go.dev/dl/"
log_has "rustup component add"
log_has "svelte-language-server"

new_case node_too_old
env_extra="STUB_NODE_VERSION=v$node_below"
run
status_is 0
err_has "ts: skipped"
err_has "required: Node.js $NODE_MIN or newer (typescript-language-server $TSLS_VERSION)"
err_has "found:    $node_below"
log_lacks "typescript-language-server@"
log_has "vscode-langservers-extracted"
log_has "svelte-language-server"
log_has "go install"

new_case node_missing
without node
run
status_is 0
err_has "ts: skipped"
err_has "web: skipped"
err_has "vue: skipped"
err_has "svelte: skipped"
log_lacks "npm"
log_has "go install"

new_case php_missing_default_run
without php
run
status_is 0
err_has "php: skipped"
out_has "php      skipped"
log_has "go install"

new_case php_missing_named
without php
run php
status_is 1
err_has "php: skipped"

new_case php_extension_missing
env_extra="STUB_PHP_MISSING=mbstring"
run php
status_is 1
err_has "found:    missing: mbstring"

new_case php_extension_probe_fails
env_extra="STUB_PHP_PROBE_FAIL=1"
run php
status_is 1
err_has "php: skipped"
err_has "found:    could not check them: php -r failed"
log_lacks "phpactor.phar"

new_case php_extension_probe_fails_in_check
mkdir -p "$tools/bin"
: >"$tools/bin/phpactor"
chmod +x "$tools/bin/phpactor"
env_extra="STUB_PHP_PROBE_FAIL=1"
run --check php
status_is 1
out_has "php      available  cannot be installed here: needs mbstring, posix, tokenizer and phar, found could not check them"

new_case php_too_old
env_extra="STUB_PHP_VERSION=$php_below"
run php
status_is 1
err_has "required: PHP $PHP_MIN or newer"
err_has "found:    $php_below"

new_case unreadable_version_is_unmet
env_extra="STUB_NODE_VERSION=banana"
run ts
status_is 1
err_has 'found:    unreadable version "banana"'

# --- independent groups --------------------------------------------------------------------

new_case one_group_fails
env_extra="STUB_FAIL=go:install"
run
status_is 1
out_has "[2/7] go: failed"
err_has "go: failed"
err_has "found:    a command failed, see its output above"
out_has "go       failed"
out_has "rust     installed"
out_has "php      installed"
log_has "svelte-language-server"

new_case failure_in_middle_of_group
env_extra="STUB_FAIL=php:--version"
run php
status_is 1
err_has "php: failed"
out_has "php      failed"
log_has "phpactor.phar"
absent "$tools/bin/phpactor"

new_case sha_mismatch
env_extra="STUB_PHAR_SHA=deadbeef"
run php
status_is 1
err_has "found:    the Phpactor download has SHA-256 deadbeef"
absent "$tools/bin/phpactor"
leftover=$(find "$tools/bin" -name '.phpactor.*' 2>/dev/null | grep -c .)
[ "$leftover" -eq 0 ] || fail "temporary Phpactor download was not removed"

new_case npm_manifest_cleanup_fails
mkdir -p "$tools"
printf '{}\n' >"$tools/package.json"
env_extra="STUB_FAIL=npm:delete"
run ts
status_is 1
log_has "npm pkg delete --prefix $tools dependencies.intelephense"
log_lacks "npm install"
out_has "ts       failed"

new_case manifest_cleanup_runs_once
mkdir -p "$tools"
printf '{}\n' >"$tools/package.json"
run ts web vue svelte
status_is 0
deletes=$(grep -c "^npm pkg delete" "$case_dir/log")
[ "$deletes" -eq 1 ] || fail "expected one manifest cleanup, found $deletes"

new_case full_run_links_node_and_codex
ln -s "$work/stub" "$case_dir/stubs/codex"
run
status_is 0
[ -L "$tools/bin/node" ] || fail "node was not linked"
[ -L "$tools/bin/codex" ] || fail "codex was not linked"

new_case named_group_without_npm_leaves_links_alone
ln -s "$work/stub" "$case_dir/stubs/codex"
run go
status_is 0
[ ! -e "$tools/bin/node" ] || fail "go must not link node"
[ ! -e "$tools/bin/codex" ] || fail "go must not link codex"
run php
[ ! -e "$tools/bin/node" ] || fail "php must not link node"
[ ! -e "$tools/bin/codex" ] || fail "php must not link codex"

new_case named_npm_group_links_node_only
ln -s "$work/stub" "$case_dir/stubs/codex"
run web
status_is 0
[ -L "$tools/bin/node" ] || fail "node was not linked for an npm group"
[ ! -e "$tools/bin/codex" ] || fail "web must not link codex"

# --- --check -------------------------------------------------------------------------------

new_case check_empty_machine
run --check
status_is 1
out_has "go       missing"
out_has "rust     missing"
out_has "php      missing"
err_lacks "skipped"
log_lacks "go install"
log_lacks "npm"
log_lacks "component add"
log_lacks "curl"
absent "$home/.local"

new_case check_all_ready
mkdir -p "$tools/bin" "$tools/node_modules/.bin"
for b in gopls phpactor; do : >"$tools/bin/$b"; chmod +x "$tools/bin/$b"; done
for b in typescript-language-server vscode-html-language-server vscode-css-language-server \
    vscode-json-language-server vue-language-server svelteserver; do
    : >"$tools/node_modules/.bin/$b"
    chmod +x "$tools/node_modules/.bin/$b"
done
ln -s "$work/stub" "$case_dir/stubs/rust-analyzer"
run --check
status_is 0
out_has "go       available"
out_has "rust     available"
out_has "web      available"
out_has "php      available"

new_case check_selected_missing
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=local"
run --check go
status_is 1
out_has "go       missing    cannot be installed here: needs Go $GO_MIN or newer (gopls $GOPLS_VERSION), found $go_below"
absent "$home/.local"

new_case check_rust_without_rustup
without rustup
run --check rust
status_is 1
out_has "rust     missing"
ln -s "$work/stub" "$case_dir/stubs/rust-analyzer"
run --check rust
status_is 1
out_has "rust     available  cannot be installed here: needs rustup"

new_case check_rustup_proxy_without_component
ln -s "$work/stub" "$case_dir/stubs/rust-analyzer"
env_extra="STUB_FAIL=rust-analyzer:--version"
run --check rust
status_is 1
out_has "rust     missing"

new_case check_standalone_rust_analyzer_with_rustup
ln -s "$work/stub" "$case_dir/stubs/rust-analyzer"
run --check rust
status_is 0
out_has "rust     available"
log_has "rust-analyzer --version"

new_case check_installed_server_with_unmet_requirement
mkdir -p "$tools/bin"
: >"$tools/bin/gopls"
chmod +x "$tools/bin/gopls"
env_extra="STUB_GO_VERSION=go$go_below STUB_GOTOOLCHAIN=local"
run --check go
status_is 1
out_has "go       available  cannot be installed here: needs Go $GO_MIN or newer"

# --- pin check -----------------------------------------------------------------------------

new_case pins_ok
run_pins
status_is 0
out_has "ok: gopls $GOPLS_VERSION requires Go $GO_MIN, GO_MIN is $GO_MIN"
out_has "ok: typescript-language-server $TSLS_VERSION requires Node.js $NODE_MIN, NODE_MIN is $NODE_MIN"
log_has "proxy.golang.org/golang.org/x/tools/gopls/@v/$GOPLS_VERSION.mod"
log_has "npm view typescript-language-server@$TSLS_VERSION engines.node"

new_case pins_go_requirement_above_minimum
env_extra="STUB_GO_MOD_GO=$go_above"
run_pins
status_is 1
err_has "gopls $GOPLS_VERSION requires Go $go_above, but GO_MIN in"
err_has "is $GO_MIN."
err_has "Raise GO_MIN to $go_above, or pin an older gopls."

new_case pins_node_requirement_above_minimum
env_extra="STUB_NPM_ENGINES=>=$node_above"
run_pins
status_is 1
err_has "typescript-language-server $TSLS_VERSION requires Node.js $node_above, but NODE_MIN in"
err_has "Raise NODE_MIN to $node_above"
out_has "ok: gopls"

new_case pins_no_node_requirement
env_extra="STUB_NPM_ENGINES="
run_pins
status_is 0
out_has "declares no Node.js requirement"

new_case pins_unreadable_requirement
env_extra="STUB_NPM_ENGINES=banana"
run_pins
status_is 1
err_has 'Could not read the Node.js requirement "banana"'

new_case pins_go_lookup_fails
env_extra="STUB_FAIL=curl:-fsS"
run_pins
status_is 1
err_has "Could not look up gopls $GOPLS_VERSION"
out_has "ok: typescript-language-server"

new_case pins_npm_lookup_fails
env_extra="STUB_FAIL=npm:view"
run_pins
status_is 1
err_has "Could not look up typescript-language-server $TSLS_VERSION"
out_has "ok: gopls"

new_case pins_duplicate_constant
sed 's/^GO_MIN=.*/&\nGO_MIN=1.0/' "$versions_file" >"$case_dir/dup.versions"
run_pins "$case_dir/dup.versions"
status_is 2
err_has "Expected exactly one GO_MIN=value line"

printf '%s tests, %s failures\n' "$tests" "$fails"
[ "$fails" -eq 0 ]
