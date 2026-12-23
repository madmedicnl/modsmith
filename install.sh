#!/usr/bin/env bash
# ModSmith Linux installer.
#
# Installs the latest beta AppImage for x86_64 Linux without root, verifies its
# SHA-256 checksum, and creates:
#   ~/.local/share/ModSmith/ModSmith.AppImage  (stable launcher target)
#   ~/.local/bin/modsmith-gui                  (starter; add this short, no-extension entry to Steam)
#   ~/.local/bin/modsmith-steam                (alias for the same starter)
#   ~/.local/bin/modsmith                      (CLI wrapper; passes --cli to the AppImage)
#   ~/.local/share/applications/modsmith.desktop (desktop app menu + nxm:// handler)
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/madmedicnl/modsmith/master/install.sh | bash
#
# Optional environment overrides:
#   MODSMITH_VERSION=1.5.11-beta      install a specific GitHub release version
#   MODSMITH_INSTALL_DIR=/path        AppImage install directory
#   MODSMITH_BIN_DIR=/path            wrapper scripts directory
#   MODSMITH_APP_DIR=/path            .desktop applications directory
#   MODSMITH_SKIP_DESKTOP=1           do not create desktop menu / nxm handler
set -euo pipefail

REPO="madmedicnl/modsmith"
DEFAULT_VERSION="1.5.11-beta"
VERSION="${MODSMITH_VERSION:-}"
INSTALL_DIR="${MODSMITH_INSTALL_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/ModSmith}"
BIN_DIR="${MODSMITH_BIN_DIR:-$HOME/.local/bin}"
APP_DIR="${MODSMITH_APP_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/applications}"

say() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

need() {
    command -v "$1" >/dev/null 2>&1 || die "Missing required command '$1'. Install it first, then rerun this installer."
}

need curl
need sha256sum
need python3

if [ "$(uname -s)" != "Linux" ]; then
    die "ModSmith is for Linux. This installer must be run on Linux (x86_64)."
fi
if [ "$(uname -m)" != "x86_64" ]; then
    die "This ModSmith AppImage is x86_64 only (detected $(uname -m))."
fi

if [ -z "$VERSION" ]; then
    say "Looking up the latest ModSmith release..."
    RELEASES_URL="https://api.github.com/repos/$REPO/releases?per_page=20"
    if RELEASES_JSON="$(curl -fsSL -H 'Accept: application/vnd.github+json' "$RELEASES_URL" 2>/dev/null)"; then
        VERSION="$(printf '%s' "$RELEASES_JSON" | python3 -c '
import json, sys
try:
    releases = json.load(sys.stdin)
except Exception:
    sys.exit(1)
for release in releases:
    if release.get("draft"):
        continue
    for asset in release.get("assets", []):
        name = asset.get("name", "")
        if name.startswith("ModSmith-") and name.endswith("-x86_64.AppImage"):
            tag = (release.get("tag_name") or "").strip()
            version = tag[1:] if tag.startswith("v") else tag
            if version:
                print(version)
                sys.exit(0)
sys.exit(1)
' 2>/dev/null || true)"
    fi
    if [ -z "$VERSION" ]; then
        warn "Could not query GitHub releases; trying fallback version $DEFAULT_VERSION."
        VERSION="$DEFAULT_VERSION"
    fi
fi

TAG="v$VERSION"
ASSET="ModSmith-${VERSION}-x86_64.AppImage"
BASE_URL="https://github.com/$REPO/releases/download/$TAG"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/modsmith-install.XXXXXX")"
cleanup() { rm -rf "$TMP_DIR"; }
trap cleanup EXIT

say "Downloading $ASSET..."
if ! curl -fL --retry 3 --connect-timeout 20 "$BASE_URL/$ASSET" -o "$TMP_DIR/$ASSET"; then
    die "Download failed: $BASE_URL/$ASSET
Set MODSMITH_VERSION to an existing release version (for example: MODSMITH_VERSION=1.5.11-beta) and retry."
fi

say "Verifying SHA-256 checksum..."
if curl -fsSL --retry 3 --connect-timeout 20 "$BASE_URL/SHA256SUMS" -o "$TMP_DIR/SHA256SUMS"; then
    EXPECTED="$(awk -v asset="$ASSET" '$2 == asset { print $1; exit }' "$TMP_DIR/SHA256SUMS")"
    if [ -n "$EXPECTED" ]; then
        ACTUAL="$(sha256sum "$TMP_DIR/$ASSET" | awk '{ print $1 }')"
        if [ "$ACTUAL" != "$EXPECTED" ]; then
            die "Checksum verification failed for $ASSET (expected $EXPECTED, got $ACTUAL)."
        fi
        say "Checksum OK."
    else
        warn "SHA256SUMS did not contain an entry for $ASSET; continuing without checksum verification."
    fi
else
    warn "Could not download SHA256SUMS; continuing without checksum verification."
fi

mkdir -p "$INSTALL_DIR" "$BIN_DIR"
if [ ! -w "$INSTALL_DIR" ]; then
    die "Cannot write to $INSTALL_DIR. Set MODSMITH_INSTALL_DIR to a writable directory and retry."
fi
if [ ! -w "$BIN_DIR" ]; then
    die "Cannot write to $BIN_DIR. Set MODSMITH_BIN_DIR to a writable directory and retry."
fi

APP_PATH="$INSTALL_DIR/ModSmith.AppImage"
VERSIONED_PATH="$INSTALL_DIR/$ASSET"
install -m 0755 "$TMP_DIR/$ASSET" "$VERSIONED_PATH"
ln -sfn "$VERSIONED_PATH" "$APP_PATH"

# Icon (optional; used by the desktop entry if it downloads successfully).
ICON_PATH="$INSTALL_DIR/modsmith.png"
if curl -fsSL --connect-timeout 20 "https://raw.githubusercontent.com/$REPO/master/assets/modsmith-logo-256.png" -o "$ICON_PATH" 2>/dev/null; then
    :
else
    rm -f "$ICON_PATH"
fi

# Drop stale symlinks first so a version bump replaces them cleanly.
rm -f "$BIN_DIR/modsmith-gui" "$BIN_DIR/modsmith-steam" "$BIN_DIR/modsmith"

say "Creating launchers in $BIN_DIR..."
cat > "$BIN_DIR/modsmith-gui" <<EOF
#!/bin/sh
set -eu
APP="$APP_PATH"
if [ ! -x "\$APP" ]; then
    printf 'error: ModSmith AppImage not found at %s\n' "\$APP" >&2
    exit 1
fi
# AppImages need libfuse2. If it is unavailable, extract and run instead.
if ! ldconfig -p 2>/dev/null | grep -q 'libfuse\.so\.2'; then
    export APPIMAGE_EXTRACT_AND_RUN="\${APPIMAGE_EXTRACT_AND_RUN:-1}"
fi
exec "\$APP" "\$@"
EOF
chmod 0755 "$BIN_DIR/modsmith-gui"
ln -s "modsmith-gui" "$BIN_DIR/modsmith-steam"

cat > "$BIN_DIR/modsmith" <<EOF
#!/bin/sh
set -eu
APP="$APP_PATH"
exec "\$APP" --cli "\$@"
EOF
chmod 0755 "$BIN_DIR/modsmith"

if [ "${MODSMITH_SKIP_DESKTOP:-0}" != "1" ]; then
    say "Registering desktop entry and nxm:// handler..."
    mkdir -p "$APP_DIR"
    DESKTOP_FILE="$APP_DIR/modsmith.desktop"
    if [ -f "$ICON_PATH" ]; then
        ICON_LINE="Icon=$ICON_PATH"
    else
        ICON_LINE="Icon=modsmith"
    fi
    cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=ModSmith
GenericName=Mod Manager and BodySlide Studio
Comment=Linux-native mod manager with integrated BodySlide/Outfit Studio and Material Swap for Fallout 4
Exec="$BIN_DIR/modsmith-gui" %u
$ICON_LINE
Terminal=false
Categories=Game;Utility;
Keywords=mod;mods;fallout;cyberpunk;starfield;bodyslide;outfitstudio;materials;
StartupNotify=true
StartupWMClass=studio-gui
MimeType=x-scheme-handler/nxm;
EOF
    chmod 0644 "$DESKTOP_FILE"
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    fi
    if command -v xdg-mime >/dev/null 2>&1; then
        xdg-mime default modsmith.desktop x-scheme-handler/nxm >/dev/null 2>&1 || true
    fi
fi

say "Installed ModSmith $VERSION"
printf '\n'
printf '  AppImage: %s\n' "$APP_PATH"
printf '  GUI starter (add this to Steam): %s\n' "$BIN_DIR/modsmith-gui"
printf '  CLI wrapper: %s\n' "$BIN_DIR/modsmith"
if [ "${MODSMITH_SKIP_DESKTOP:-0}" != "1" ]; then
    printf '  Desktop menu entry: %s\n' "$APP_DIR/modsmith.desktop"
fi
printf '\n'
printf 'Steam: Steam -> Games -> Add a Non-Steam Game... -> Browse -> choose:\n'
printf '  %s\n' "$BIN_DIR/modsmith-gui"
printf '\n'
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *)
        printf 'Note: %s is not in your PATH yet. Add this line to ~/.profile and log in again:\n' "$BIN_DIR"
        printf '\n  export PATH="%s:$PATH"\n\n' "$BIN_DIR"
        ;;
esac
printf 'Start the app from the menu, or run: %s\n' "$BIN_DIR/modsmith-gui"
printf 'CLI help: %s --help\n' "$BIN_DIR/modsmith"
printf 'If you use the nxm:// browser links, log out and back in once so the desktop MIME cache is refreshed.\n'
