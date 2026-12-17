#!/bin/sh
# Builds the macOS app and disk image for the IDE, on a Mac, into target/installer/:
#
#   RhubarbPi Studio.app                          universal (Apple Silicon and Intel), macOS 11+
#   rhubarbpi-studio-<version>-macos-universal.dmg  drag the app onto Applications
#
# Needs Rust (rustup) and the Xcode command line tools (xcode-select --install).
# The app is signed ad hoc, not with an Apple Developer ID: see the README for
# how to open it the first time.
# Usage: packaging/build-installer-macos.sh [--no-build]
set -eu
umask 022

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MAC="$ROOT/packaging/macos"
OUT="$ROOT/target/installer"
APP_NAME="RhubarbPi Studio"

[ "$(uname -s)" = Darwin ] || { echo "This script runs on macOS." >&2; exit 1; }

build=1
[ "${1:-}" = --no-build ] && build=0

cd "$ROOT"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/plc-ide/Cargo.toml | head -n1)
[ -n "$version" ] || { echo "Could not read the version from crates/plc-ide/Cargo.toml" >&2; exit 1; }

export MACOSX_DEPLOYMENT_TARGET=11.0
targets="aarch64-apple-darwin x86_64-apple-darwin"
if [ "$build" = 1 ]; then
    rustup target add $targets
    for t in $targets; do
        cargo build --release -p plc-ide --target "$t"
    done
fi

mkdir -p "$OUT"
app="$OUT/$APP_NAME.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# One binary for both kinds of Mac
lipo -create -output "$app/Contents/MacOS/rhubarbpi-studio" \
    "$ROOT/target/aarch64-apple-darwin/release/plc-ide" \
    "$ROOT/target/x86_64-apple-darwin/release/plc-ide"
strip -x "$app/Contents/MacOS/rhubarbpi-studio"
sed "s/@VERSION@/$version/g" "$MAC/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null
cp "$MAC/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
printf 'APPL????' > "$app/Contents/PkgInfo"

# Ad hoc signature: Apple Silicon Macs refuse to run unsigned code at all
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"

# The disk image: the app, a link to Applications to drag it onto, and the example
stage="$OUT/dmg-stage"
rm -rf "$stage"
mkdir -p "$stage/Example"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
git show HEAD:Conveyor_demo.piproj > "$stage/Example/Conveyor_demo.piproj"
cp README.md LICENSE "$stage/"

dmg="$OUT/rhubarbpi-studio-$version-macos-universal.dmg"
rm -f "$dmg"
hdiutil create -quiet -volname "$APP_NAME $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"
rm -rf "$stage"

cd "$OUT"
lipo -archs "$app/Contents/MacOS/rhubarbpi-studio"
shasum -a 256 "$(basename "$dmg")"
