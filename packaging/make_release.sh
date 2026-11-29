#!/bin/sh
# Build the release archive of DB Viewer for Linux (x86_64):
#   packaging/make_release.sh
# Runs the tests and builds the release binary in a container with an older
# Linux (Debian 11, glibc 2.31), so that the program runs on practically all
# current distributions, and writes
#   target/dist/db_viewer-<version>-linux-x86_64.tar.gz  and its .sha256 file.
# Needs podman. Run it from a clean working tree on the commit that is
# released.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
NAME="db_viewer-$VERSION-linux-x86_64"
DIST="$ROOT/target/dist"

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

echo "Release archive: $DIST/$NAME.tar.gz (needs glibc $NEWEST or newer)"
cat "$DIST/$NAME.tar.gz.sha256"
