#!/usr/bin/env bash
# Build a reproducible x86_64 ModSmith AppImage in a Debian 12 (glibc 2.36) container.
#
# Usage: packaging/build-appimage.sh
# Environment overrides:
#   VERSION=2.1.4  OUT_DIR=dist  WORK_DIR=target/appimage-work
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-2.1.4}"
ARCH="x86_64"
OUT_DIR="${OUT_DIR:-$ROOT/dist}"
WORK_DIR="${WORK_DIR:-$ROOT/target/appimage-work}"
TARGET_DIR="${TARGET_DIR:-$ROOT/target/appimage-bookworm}"
RUST_IMAGE="${RUST_IMAGE:-rust:1.98.1-bookworm}"
APPIMAGETOOL_URL="${APPIMAGETOOL_URL:-https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage}"

mkdir -p "$OUT_DIR" "$WORK_DIR" "$TARGET_DIR/cargo-registry"
WORK_DIR="$(cd "$WORK_DIR" && pwd)"
TARGET_DIR="$(cd "$TARGET_DIR" && pwd)"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

echo "==> Building release binaries in $RUST_IMAGE (glibc 2.36)"
docker run --rm \
    -v "$ROOT:/src" \
    -v "$TARGET_DIR/target:/target" \
    -v "$TARGET_DIR/cargo-registry:/usr/local/cargo/registry" \
    -w /src -e CARGO_TARGET_DIR=/target \
    "$RUST_IMAGE" cargo build --release -p modsmith -p modsmith-studio --bins

echo "==> Collecting runtime libraries from the build container"
LIB_DIR="$WORK_DIR/libs"
rm -rf "$LIB_DIR"
mkdir -p "$LIB_DIR"
docker run --rm -v "$TARGET_DIR/target:/target:ro" -v "$LIB_DIR:/libs" "$RUST_IMAGE" sh -eu -c '
{
    for bin in studio-gui modsmith nifview; do
        ldd "/target/release/$bin"
    done
    for extra in /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 /usr/lib/x86_64-linux-gnu/libxkbcommon.so.0; do
        [ -e "$extra" ] && ldd "$extra"
    done
} | awk "/=> \\/.*lib/ {print \$3} /^\\// {print \$1}" | sort -u | while read -r lib; do
    base="$(basename "$lib")"
    case "$base" in
        libc.so.*|libm.so.*|libdl.so.*|libpthread.so.*|librt.so.*|ld-linux*.so.*)
            ;;
        *)
            cp -L "$lib" "/libs/$base"
            ;;
    esac
done
cp -L /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 /libs/libxkbcommon-x11.so.0
'

APPDIR="$WORK_DIR/ModSmith.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
    "$APPDIR/usr/share/licenses/modsmith"

cp "$TARGET_DIR/target/release/studio-gui" "$APPDIR/usr/bin/"
cp "$TARGET_DIR/target/release/modsmith" "$APPDIR/usr/bin/"
cp "$TARGET_DIR/target/release/nifview" "$APPDIR/usr/bin/"
strip --strip-unneeded "$APPDIR/usr/bin/"* 2>/dev/null || true
cp "$LIB_DIR"/* "$APPDIR/usr/lib/"
cp "$ROOT/packaging/AppRun" "$APPDIR/AppRun"
chmod +x "$APPDIR/AppRun"
cp "$ROOT/packaging/modsmith.desktop" "$APPDIR/modsmith.desktop"
cp "$ROOT/packaging/modsmith.desktop" "$APPDIR/usr/share/applications/modsmith.desktop"
cp "$ROOT/assets/modsmith-logo-256.png" "$APPDIR/modsmith.png"
cp "$ROOT/assets/modsmith-logo-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/modsmith.png"
cp "$ROOT/LICENSE" "$APPDIR/usr/share/licenses/modsmith/LICENSE"
cp "$ROOT/vendor/nifly/LICENSE" "$APPDIR/usr/share/licenses/modsmith/NIFLY_LICENSE"
cp "$ROOT/crates/studio/assets/fonts/OFL.txt" "$APPDIR/usr/share/licenses/modsmith/FONT_OFL.txt"
cp "$ROOT/README.md" "$APPDIR/usr/share/licenses/modsmith/README.md"

APPIMAGETOOL="$WORK_DIR/appimagetool-x86_64.AppImage"
if [ ! -x "$APPIMAGETOOL" ]; then
    echo "==> Downloading appimagetool"
    curl -fsSL "$APPIMAGETOOL_URL" -o "$APPIMAGETOOL"
    chmod +x "$APPIMAGETOOL"
fi
EXTRACTED="$WORK_DIR/appimagetool-extracted"
if [ ! -x "$EXTRACTED/squashfs-root/AppRun" ]; then
    rm -rf "$EXTRACTED"
    mkdir -p "$EXTRACTED"
    (cd "$EXTRACTED" && "$APPIMAGETOOL" --appimage-extract >/dev/null)
fi

OUTPUT="$OUT_DIR/ModSmith-${VERSION}-${ARCH}.AppImage"
echo "==> Packaging $OUTPUT"
rm -f "$OUTPUT"
ARCH="$ARCH" "$EXTRACTED/squashfs-root/AppRun" "$APPDIR" "$OUTPUT"
chmod +x "$OUTPUT"
echo "==> Built $OUTPUT"
ls -lh "$OUTPUT"
