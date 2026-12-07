#!/bin/bash
# Builds "PTZ Camera Control.app" for Apple Silicon Macs and zips it into dist/.
# Runs on a Mac (GitHub's macos-14 build machines, or any Apple Silicon Mac with Rust):
#   bash packaging/macos/bundle.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
TARGET=aarch64-apple-darwin
APP="dist/PTZ Camera Control.app"
ZIP="dist/ptz-control-${VERSION}-macos-apple-silicon.zip"

rustup target add "$TARGET" >/dev/null 2>&1 || true
cargo build --release --target "$TARGET"

rm -rf "$APP" "$ZIP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/$TARGET/release/ptz-control" "$APP/Contents/MacOS/ptz-control"
sed "s/@VERSION@/${VERSION}/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# Apple Silicon only runs signed programs: an ad-hoc signature (no Apple developer account).
codesign --force --deep --sign - "$APP"
codesign --verify --verbose "$APP"

# ditto keeps the bundle's attributes intact inside the zip.
(cd dist && ditto -c -k --sequesterRsrc --keepParent "PTZ Camera Control.app" "$(basename "$ZIP")")
echo "Built $ZIP"
