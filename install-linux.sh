#!/bin/sh
# Adds Datadam to the application menu of the current user, or removes it again.
# It does not build or install the program itself. See "Building and running" in
# CONTRIBUTING.md.
#
#   ./install-linux.sh [path to datadam]
#   ./install-linux.sh --uninstall
set -eu

fail() {
    echo "install-linux.sh: $1" >&2
    exit 1
}

[ "$(uname -s)" != Darwin ] || fail "this is for Linux; on a Mac, use Datadam.app"
[ $# -le 1 ] || fail "usage: $0 [path to datadam | --uninstall]"

assets=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)/assets
data=${XDG_DATA_HOME:-$HOME/.local/share}
entry=$data/applications/datadam.desktop
icon=$data/icons/hicolor/scalable/apps/datadam.svg

# Some desktops only see a change after this. Without these tools there is no
# cache to refresh.
refresh() {
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database -q "$data/applications" || true
    fi
    if [ -f "$data/icons/hicolor/icon-theme.cache" ] &&
        command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -qtf "$data/icons/hicolor" || true
    fi
}

case ${1-} in
--uninstall)
    rm -f "$entry" "$icon"
    refresh
    echo "Removed Datadam from the application menu. The program itself is still there."
    exit
    ;;
-*) fail "usage: $0 [path to datadam | --uninstall]" ;;
"")
    program=$(command -v datadam) || program=${CARGO_HOME:-$HOME/.cargo}/bin/datadam
    ;;
*) program=$1 ;;
esac

[ -f "$program" ] && [ -x "$program" ] ||
    fail "no program at $program; first run: cargo install --locked --path crates/datadam"
program=$(CDPATH='' cd -- "$(dirname -- "$program")" && pwd)/$(basename -- "$program")
# These have a special meaning in a desktop entry or in sed.
case $program in
*[\"\`\$\\%\|\&]* | *"
"*) fail "cannot use a path with special characters: $program" ;;
esac

# The full path, because a desktop session often lacks ~/.cargo/bin in its PATH.
mkdir -p "$(dirname -- "$entry")" "$(dirname -- "$icon")"
sed -e "s|^TryExec=.*|TryExec=$program|" -e "s|^Exec=.*|Exec=\"$program\"|" \
    "$assets/linux/datadam.desktop" >"$entry"
cp "$assets/logo/datadam-icon.svg" "$icon"
chmod 644 "$entry" "$icon"
refresh
echo "Added Datadam to the application menu: $entry"
