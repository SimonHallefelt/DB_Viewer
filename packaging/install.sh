#!/bin/sh
# Install DB Viewer for the current user (no root needed):
#   ./install.sh              install into ~/.local
#   ./install.sh --uninstall  remove what install.sh installed
# Another prefix can be chosen with PREFIX, e.g. PREFIX=/usr/local (as root).
#
# Run it from the unpacked release folder, or from the project folder after
# `cargo build --release`.
set -eu

PREFIX=${PREFIX:-"$HOME/.local"}
BIN="$PREFIX/bin/db_viewer"
DESKTOP="$PREFIX/share/applications/db_viewer.desktop"
ICON="$PREFIX/share/icons/hicolor/scalable/apps/db_viewer.svg"
DOCS="$PREFIX/share/doc/db_viewer"

refresh() {
    # Let the desktop notice the new or removed entry; both tools are optional.
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
    fi
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN" "$DESKTOP" "$ICON"
    rm -rf "$DOCS"
    refresh
    echo "DB Viewer was removed from $PREFIX."
    exit 0
fi
if [ $# -gt 0 ]; then
    echo "Usage: $0 [--uninstall]" >&2
    exit 2
fi

# The files are next to this script in a release folder, or in the project.
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -f "$HERE/db_viewer" ]; then
    SRC_BIN="$HERE/db_viewer"; SRC_DESKTOP="$HERE/db_viewer.desktop"; SRC_ICON="$HERE/db_viewer.svg"; SRC_DOCS="$HERE"
else
    ROOT="$HERE/.."
    SRC_BIN="$ROOT/target/release/db_viewer"; SRC_DESKTOP="$HERE/db_viewer.desktop"; SRC_ICON="$ROOT/images/src/app_icon.svg"; SRC_DOCS="$ROOT"
fi
if [ ! -f "$SRC_BIN" ]; then
    echo "The program was not found at $SRC_BIN; run 'cargo build --release' first." >&2
    exit 1
fi

install -Dm755 "$SRC_BIN" "$BIN"
install -Dm644 "$SRC_ICON" "$ICON"
# The desktop entry starts the installed program by its full path, so it
# also works when the bin folder is not in PATH.
mkdir -p "$(dirname -- "$DESKTOP")"
sed -e "s|^Exec=db_viewer |Exec=\"$BIN\" |" -e "s|^TryExec=db_viewer$|TryExec=$BIN|" "$SRC_DESKTOP" > "$DESKTOP"
chmod 644 "$DESKTOP"
for f in README.md LICENSE THIRD_PARTY_LICENSES.md; do
    install -Dm644 "$SRC_DOCS/$f" "$DOCS/$f"
done
refresh
echo "DB Viewer was installed into $PREFIX."
echo "Start it from the applications overview, or run: $BIN"
