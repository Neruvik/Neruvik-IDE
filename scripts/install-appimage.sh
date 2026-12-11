#!/bin/sh
# Interactive Neruvik AppImage installer for Linux.
# Downloads the latest release from GitHub Releases, asks for the install path
# and whether to add a menu entry.
set -eu

repo="${NERUVIK_REPO:-Neruvik/Neruvik-IDE}"
api="https://api.github.com/repos/$repo"

for command in curl jq; do
  if ! command -v "$command" >/dev/null 2>&1; then
    echo "This installer needs '$command'. Install it and run the script again." >&2
    exit 1
  fi
done

# Quotes a path for the Exec key of a desktop entry, which applies both string
# escaping and argument quoting.
desktop_quote() {
  # shellcheck disable=SC2016 # The backtick and '$' are literal sed patterns.
  printf '"%s"' "$(printf '%s' "$1" | sed \
    -e 's/\\/\\\\\\\\/g' \
    -e 's/"/\\\\"/g' \
    -e 's/`/\\\\`/g' \
    -e 's/\$/\\\\$/g')"
}

arch="$(uname -m)"
case "$arch" in
  x86_64|aarch64) ;;
  *) echo "unsupported architecture: $arch" >&2; exit 1 ;;
esac

default_bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
default_data="${XDG_DATA_HOME:-$HOME/.local/share}"
default_menu_dir="$default_data/applications"
default_icon_dir="$default_data/icons/hicolor/256x256/apps"

echo "Neruvik IDE — AppImage installer"
echo "Detected architecture: $arch"

# Fetch the latest release from GitHub Releases.
release_info="$(curl --fail --silent --show-error "$api/releases/latest")"
tag="$(printf '%s' "$release_info" | jq -r .tag_name)"
if [ -z "$tag" ] || [ "$tag" = "null" ]; then
  echo "Failed to fetch the latest release from $api/releases/latest" >&2
  exit 1
fi
version="${tag#v}"

asset="neruvik-${version}-${arch}.AppImage"
url="https://github.com/$repo/releases/download/$tag/$asset"

echo "Latest version: $tag"

# Install path. The shell does not expand '~' in typed input, so do it here.
printf 'Install path [%s]: ' "$default_bin"
read -r install_dir || true
install_dir="${install_dir:-$default_bin}"
case "$install_dir" in
  \~) install_dir="$HOME" ;;
  \~/*) install_dir="$HOME/${install_dir#??}" ;;
esac
mkdir -p -- "$install_dir"
# The menu entry needs an absolute path.
install_dir="$(CDPATH='' cd -- "$install_dir" && pwd)"
# Checked on the absolute path: desktop launchers cannot start a program whose path contains these.
case "$install_dir" in
  *%*|*=*) echo "The install path must not contain '%' or '='." >&2; exit 1 ;;
esac

# Download next to the destination and rename, so a failed or interrupted
# download leaves an existing install intact, even while it is running.
dest="$install_dir/neruvik"
# Fail early; 'mv -T' below covers a directory created during the download.
if [ -d "$dest" ]; then
  echo "$dest is a directory; choose another install path." >&2
  exit 1
fi
tmp="$(mktemp "$install_dir/.neruvik.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
echo "Downloading: $url"
curl --fail --silent --show-error -L -o "$tmp" "$url"
chmod 755 "$tmp"
# -T never moves the file into a directory of that name.
mv -fT "$tmp" "$dest"
echo "Installed: $dest"

# Add to application menu?
printf 'Add to application menu? (y/n) [y]: '
read -r add_menu || true
add_menu="${add_menu:-y}"
case "$add_menu" in
  y|Y)
    mkdir -p "$default_menu_dir" "$default_icon_dir"
    # Resolve the default branch via the GitHub API instead of hardcoding 'main'.
    default_branch="$(curl --fail --silent --show-error "$api" | jq -r .default_branch)"
    if [ -z "$default_branch" ] || [ "$default_branch" = "null" ]; then
      default_branch="main"
    fi
    icon_url="https://raw.githubusercontent.com/$repo/$default_branch/assets/neruvik-icon.png"
    if curl --fail --silent --show-error -o "$default_icon_dir/neruvik-ide.png" "$icon_url"; then
      echo "Icon saved to $default_icon_dir/neruvik-ide.png"
    else
      echo "Warning: failed to download icon; menu entry will have no icon." >&2
    fi
    cat > "$default_menu_dir/neruvik-ide.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=Neruvik
Comment=Native IDE in Rust
Exec=$(desktop_quote "$dest") %f
Icon=neruvik-ide
StartupWMClass=neruvik-ide
Terminal=false
Categories=Development;IDE;
ENTRY
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database "$default_menu_dir" 2>/dev/null || true
    fi
    echo "Added menu entry: $default_menu_dir/neruvik-ide.desktop"
    ;;
  *)
    echo "Skipped adding to menu."
    ;;
esac

echo "Done. Run: $dest"
