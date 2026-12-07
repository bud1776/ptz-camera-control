#!/bin/bash
# Builds the Linux packages into dist/:
#   ptz-control-<ver>-linux-amd64.deb      (Debian, Ubuntu, Mint...: install with apt / double-click)
#   ptz-control-<ver>-linux-x86_64.AppImage (any distribution: make it executable and run it)
# Runs on x86_64 Linux (GitHub's ubuntu-22.04 machines, or any Debian/Ubuntu with Rust):
#   bash packaging/linux/build.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
mkdir -p dist

cargo build --release

# .deb
command -v cargo-deb >/dev/null || cargo install cargo-deb --locked
cargo deb --no-build --output "dist/ptz-control-${VERSION}-linux-amd64.deb"

# AppImage: an AppDir with the program, its menu entry and icon, packed by appimagetool.
APPDIR=dist/AppDir
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
cp target/release/ptz-control "$APPDIR/usr/bin/"
cp packaging/linux/ptz-control.desktop "$APPDIR/usr/share/applications/"
cp packaging/linux/ptz-control.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/"
cp packaging/linux/ptz-control.desktop packaging/linux/ptz-control.png "$APPDIR/"
ln -sf usr/bin/ptz-control "$APPDIR/AppRun"

TOOL=dist/appimagetool-x86_64.AppImage
if [ ! -x "$TOOL" ]; then
    curl -fsSL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$TOOL"
fi
# Extract-and-run: no FUSE needed on build machines.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "dist/ptz-control-${VERSION}-linux-x86_64.AppImage"
chmod +x "dist/ptz-control-${VERSION}-linux-x86_64.AppImage"

ls -l dist/*.deb dist/*.AppImage
