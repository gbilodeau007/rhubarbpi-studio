#!/bin/sh
# Builds the Windows installer for the IDE and CommTest on Linux, into target/installer/:
#
#   rhubarbpi-studio-<version>-windows-x86_64-setup.exe   NSIS installer
#   rhubarbpi-studio-<version>-windows-x86_64.zip         the plain .exe files, for those who'd rather not install
#
# Needs: rustup target add x86_64-pc-windows-gnu; apt install mingw-w64 nsis
# Usage: packaging/build-installer-windows.sh [--no-build]
set -eu
umask 022

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=x86_64-pc-windows-gnu
OUT="$ROOT/target/installer"
WIN="$ROOT/packaging/windows"

build=1
[ "${1:-}" = --no-build ] && build=0

cd "$ROOT"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/plc-ide/Cargo.toml | head -n1)
[ -n "$version" ] || { echo "Could not read the version from crates/plc-ide/Cargo.toml" >&2; exit 1; }

for tool in x86_64-w64-mingw32-gcc makensis; do
    command -v "$tool" >/dev/null || { echo "$tool is missing: sudo apt install mingw-w64 nsis" >&2; exit 1; }
done

if [ "$build" = 1 ]; then
    cargo build --release -p plc-ide -p plc-commtest --target "$TARGET"
fi
exe="$ROOT/target/$TARGET/release/plc-ide.exe"
ctexe="$ROOT/target/$TARGET/release/rhubarbpi-commtest.exe"
for e in "$exe" "$ctexe"; do
    [ -f "$e" ] || { echo "$e is missing: build it first" >&2; exit 1; }
done

mkdir -p "$OUT"
stage="$OUT/windows-stage"
rm -rf "$stage"
mkdir -p "$stage/examples"
cp "$exe" "$stage/rhubarbpi-studio.exe"
cp "$ctexe" "$stage/rhubarbpi-commtest.exe"
x86_64-w64-mingw32-strip "$stage/rhubarbpi-studio.exe" "$stage/rhubarbpi-commtest.exe"
# Windows line endings, so Notepad shows them properly
sed 's/$/\r/' README.md > "$stage/README.md"
sed 's/$/\r/' LICENSE > "$stage/LICENSE"
git show HEAD:Conveyor_demo.piproj > "$stage/examples/Conveyor_demo.piproj"

setup="$OUT/rhubarbpi-studio-$version-windows-x86_64-setup.exe"
# makensis looks for the icon next to the script
(cd "$WIN" && makensis -V2 -DVERSION="$version" -DSTAGE="$stage" -DOUTFILE="$setup" installer.nsi)

zip="$OUT/rhubarbpi-studio-$version-windows-x86_64.zip"
rm -f "$zip"
rm -rf "$OUT/rhubarbpi-studio-$version-windows"
cp -r "$stage" "$OUT/rhubarbpi-studio-$version-windows"
(cd "$OUT" && python3 -I -c '
import os, sys, zipfile
root, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for d, _, files in os.walk(root):
        for f in sorted(files):
            p = os.path.join(d, f)
            z.write(p, os.path.relpath(p, os.path.dirname(root)))
' "rhubarbpi-studio-$version-windows" "$zip")
rm -rf "$stage" "$OUT/rhubarbpi-studio-$version-windows"

cd "$OUT"
sha256sum "$(basename "$setup")" "$(basename "$zip")"
