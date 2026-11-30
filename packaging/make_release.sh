#!/bin/sh
# Build the release archives of DB Viewer for Linux and Windows (x86_64):
#   packaging/make_release.sh
# Runs the tests and builds the programs with podman: Linux in a container
# with an older Linux (Debian 11, glibc 2.31), so that the program runs on
# practically all current distributions; Windows with MinGW-w64, its tests
# run with Wine (image from packaging/windows/Containerfile). It writes
#   target/distribution-release-builds/db_viewer-<version>-linux-x86_64.tar.gz
#   target/distribution-release-builds/db_viewer-<version>-windows-x86_64.zip
# and a .sha256 file for each. Run it from a clean working tree on the
# commit that is released.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
NAME="db_viewer-$VERSION-linux-x86_64"
WIN_NAME="db_viewer-$VERSION-windows-x86_64"
DIST="$ROOT/target/distribution-release-builds"

if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    echo "The working tree has uncommitted changes; commit them first." >&2
    exit 1
fi

# The official Rust image (Rust 1.95, the minimum version of Cargo.toml),
# pinned by its digest so every release is built with the same image.
IMAGE="docker.io/library/rust:1.95-bullseye@sha256:646e8ceea789b00c5cfa339816a3ed44940dbf1651dc167b78f3c0aefcae0025"
# The crate cache stays in target/container, the build in
# target/builds/linux-x86_64. SELinux
# relabelling is switched off for this container instead of relabelling the
# project folder.
podman run --rm --security-opt label=disable \
    -v "$ROOT":/src -w /src \
    -e CARGO_HOME=/src/target/container/cargo \
    -e CARGO_TARGET_DIR=/src/target/builds/linux-x86_64 \
    "$IMAGE" sh -c 'cargo test --release --locked && cargo build --release --locked'
BIN="$ROOT/target/builds/linux-x86_64/release/db_viewer"

# Refuse a binary that needs a newer C library than the container has.
NEWEST=$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)
if [ "$(printf '%s\n2.31\n' "$NEWEST" | sort -V | tail -n 1)" != "2.31" ]; then
    echo "The binary needs glibc $NEWEST, newer than 2.31." >&2
    exit 1
fi

rm -rf "${DIST:?}/$NAME" "$DIST/$NAME.tar.gz" "$DIST/$NAME.tar.gz.sha256"
mkdir -p "$DIST/$NAME"
install -m755 "$BIN" "$DIST/$NAME/db_viewer"
install -m755 packaging/install.sh "$DIST/$NAME/install.sh"
install -m644 packaging/db_viewer.desktop "$DIST/$NAME/db_viewer.desktop"
install -m644 images/src/app_icon.svg "$DIST/$NAME/db_viewer.svg"
for f in README.md CHANGELOG.md LICENSE THIRD_PARTY_LICENSES.md; do
    install -m644 "$f" "$DIST/$NAME/$f"
done

# Reproducible archive: fixed order, owner and modification time (the
# time of the released commit).
STAMP=$(git log -1 --format=%ct)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$STAMP" \
    -C "$DIST" -czf "$DIST/$NAME.tar.gz" "$NAME"
(cd "$DIST" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")

# --- Windows ---------------------------------------------------------------

# The build image (podman reuses its cached layers when nothing changed).
podman build -q -t db_viewer-windows-build packaging/windows >/dev/null
win() {
    podman run --rm --security-opt label=disable \
        -v "$ROOT":/src -w /src \
        -e CARGO_HOME=/src/target/container/cargo \
        -e CARGO_TARGET_DIR=/src/target/builds/windows-x86_64 \
        db_viewer-windows-build "$@"
}
OUT="$ROOT/target/builds/windows-x86_64/x86_64-pc-windows-gnu/release"
win cargo test --release --locked
# The terminal program first, then the application (same file name).
win cargo build --release --locked --features console
cp "$OUT/db_viewer.exe" "$OUT/db_viewer-cli.exe"
win cargo build --release --locked

# The application must not open a console window, the terminal program must.
subsystem() { objdump -p "$1" | sed -n 's/^Subsystem.*(\(.*\))$/\1/p'; }
[ "$(subsystem "$OUT/db_viewer.exe")" = "Windows GUI" ] || { echo "db_viewer.exe is not a Windows GUI program." >&2; exit 1; }
[ "$(subsystem "$OUT/db_viewer-cli.exe")" = "Windows CUI" ] || { echo "db_viewer-cli.exe is not a console program." >&2; exit 1; }

rm -rf "${DIST:?}/$WIN_NAME" "$DIST/$WIN_NAME.zip" "$DIST/$WIN_NAME.zip.sha256"
mkdir -p "$DIST/$WIN_NAME"
for f in db_viewer.exe db_viewer-cli.exe; do
    install -m755 "$OUT/$f" "$DIST/$WIN_NAME/$f"
done
for f in README.md CHANGELOG.md LICENSE THIRD_PARTY_LICENSES.md; do
    install -m644 "$f" "$DIST/$WIN_NAME/$f"
done

# Reproducible zip: fixed order and the time of the released commit.
python3 -I - "$DIST" "$WIN_NAME" "$STAMP" <<'PYTHON'
import os, sys, time, zipfile
dist, name, stamp = sys.argv[1], sys.argv[2], int(sys.argv[3])
date = time.gmtime(stamp)[:6]
with zipfile.ZipFile(os.path.join(dist, name + ".zip"), "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    folder = zipfile.ZipInfo(name + "/", date)
    folder.external_attr = (0o40755 << 16) | 0x10
    z.writestr(folder, b"")
    for f in sorted(os.listdir(os.path.join(dist, name))):
        info = zipfile.ZipInfo(name + "/" + f, date)
        info.external_attr = (0o100755 if f.endswith(".exe") else 0o100644) << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        with open(os.path.join(dist, name, f), "rb") as src:
            z.writestr(info, src.read(), compresslevel=9)
PYTHON
(cd "$DIST" && sha256sum "$WIN_NAME.zip" > "$WIN_NAME.zip.sha256")

echo "Release archives in $DIST:"
echo "  $NAME.tar.gz (Linux, needs glibc $NEWEST or newer)"
echo "  $WIN_NAME.zip (Windows 10 and 11)"
cat "$DIST/$NAME.tar.gz.sha256" "$DIST/$WIN_NAME.zip.sha256"
