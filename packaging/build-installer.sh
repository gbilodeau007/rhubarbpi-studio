#!/bin/sh
# Builds the Linux installers for the IDE and CommTest into target/installer/:
#
#   rhubarbpi-studio-<version>-linux-x86_64.run   self-extracting; installs for one
#                                                  user without root, or with --system
#   rhubarbpi-studio_<version>_amd64.deb           for Debian/Ubuntu (apt install ./file.deb)
#
# Usage: packaging/build-installer.sh [--no-build]   (--no-build packs the existing release binaries)
set -eu
umask 022

ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP=rhubarbpi-studio
CT=rhubarbpi-commtest
LINUX="$ROOT/packaging/linux"
OUT="$ROOT/target/installer"

build=1
[ "${1:-}" = --no-build ] && build=0

cd "$ROOT"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/plc-ide/Cargo.toml | head -n1)
[ -n "$version" ] || { echo "Could not read the version from crates/plc-ide/Cargo.toml" >&2; exit 1; }

if [ "$build" = 1 ]; then
    cargo build --release -p plc-ide -p plc-commtest
fi
bin="$ROOT/target/release/plc-ide"
ctbin="$ROOT/target/release/$CT"
for b in "$bin" "$ctbin"; do
    [ -x "$b" ] || { echo "$b is missing: build it first" >&2; exit 1; }
done

rm -rf "$OUT"
mkdir -p "$OUT"

# ---- Payload shared by both installers -------------------------------------
payload="$OUT/$APP-$version"
mkdir -p "$payload/icons" "$payload/examples"
cp "$bin" "$payload/$APP"
cp "$ctbin" "$payload/$CT"
strip "$payload/$APP" "$payload/$CT" 2>/dev/null || true
cp "$LINUX/install.sh" "$LINUX/uninstall.sh" "$LINUX/$APP.desktop" "$LINUX/$CT.desktop" "$LINUX/$APP.xml" "$payload/"
cp "$LINUX"/icons/*.png "$payload/icons/"
cp README.md LICENSE "$payload/"
# The example as committed, not any local edits to it
git show HEAD:Conveyor_demo.piproj > "$payload/examples/Conveyor_demo.piproj"
chmod 755 "$payload/$APP" "$payload/$CT" "$payload/install.sh" "$payload/uninstall.sh"

# ---- Self-extracting .run --------------------------------------------------
run="$OUT/$APP-$version-linux-x86_64.run"
cat > "$run" <<EOF
#!/bin/sh
# RhubarbPi Studio $version installer for Linux x86_64.
#   sh $(basename "$run")              install for you only (~/.local)
#   sudo sh $(basename "$run") --system  install for every user (/usr/local)
#   sh $(basename "$run") --uninstall  remove it (add --system if installed that way)
#   sh $(basename "$run") --extract DIR  only unpack the files into DIR
set -eu
umask 022
case "\${1:-}" in -h|--help) sed -n '2,6s/^# //p' "\$0"; exit 0 ;; esac
skip=\$(awk '/^__PAYLOAD_BELOW__\$/ { print NR + 1; exit }' "\$0")
if [ "\${1:-}" = --extract ]; then
    dest=\${2:?--extract needs a folder}
    mkdir -p "\$dest"
    tail -n +"\$skip" "\$0" | tar -xzf - -C "\$dest"
    echo "Unpacked into \$dest/$APP-$version"
    exit 0
fi
tmp=\$(mktemp -d "\${TMPDIR:-/tmp}/$APP.XXXXXX")
trap 'rm -rf "\$tmp"' EXIT INT TERM
tail -n +"\$skip" "\$0" | tar -xzf - -C "\$tmp"
sh "\$tmp/$APP-$version/install.sh" "\$@"
exit \$?
__PAYLOAD_BELOW__
EOF
tar -C "$OUT" -czf - --owner=0 --group=0 "$APP-$version" >> "$run"
chmod 755 "$run"

# ---- Debian package --------------------------------------------------------
deb="$OUT/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/share/applications" "$deb/usr/share/mime/packages" \
    "$deb/usr/share/doc/$APP" "$deb/usr/share/$APP/examples"
install -m 755 "$payload/$APP" "$deb/usr/bin/$APP"
install -m 755 "$payload/$CT" "$deb/usr/bin/$CT"
install -m 644 "$LINUX/$APP.desktop" "$deb/usr/share/applications/$APP.desktop"
install -m 644 "$LINUX/$CT.desktop" "$deb/usr/share/applications/$CT.desktop"
install -m 644 "$LINUX/$APP.xml" "$deb/usr/share/mime/packages/$APP.xml"
for png in "$LINUX"/icons/*.png; do
    size=$(basename "$png" .png)
    install -D -m 644 "$png" "$deb/usr/share/icons/hicolor/${size}x${size}/apps/$APP.png"
done
install -m 644 README.md "$deb/usr/share/doc/$APP/README.md"
install -m 644 LICENSE "$deb/usr/share/doc/$APP/copyright"
install -m 644 "$payload/examples/Conveyor_demo.piproj" "$deb/usr/share/$APP/examples/"
size_kb=$(du -sk "$deb/usr" | cut -f1)

cat > "$deb/DEBIAN/control" <<EOF
Package: $APP
Version: $version
Architecture: amd64
Maintainer: gbilodeau007 <4765325+gbilodeau007@users.noreply.github.com>
Installed-Size: $size_kb
Depends: libc6 (>= 2.39), libgcc-s1
Recommends: libcap2-bin, libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, libxcursor1, libxi6, libxrandr2, xdg-desktop-portal
Section: devel
Priority: optional
Homepage: https://github.com/gbilodeau007/rhubarbpi-studio
Description: PLC programming IDE for Raspberry Pi and Pi Pico
 RhubarbPi Studio is a ladder and Structured Text programming environment
 with a simulator, a compiler and online monitoring for Raspberry Pi and
 Raspberry Pi Pico PLC runtimes.
 .
 It also installs RhubarbPi CommTest (rhubarbpi-commtest), a Modbus TCP,
 OPC UA and Profinet client for testing and debugging PLCs and other devices.
 The package grants /usr/bin/rhubarbpi-commtest the CAP_NET_RAW capability,
 so its Profinet tab can use raw Ethernet without running as root.
EOF
cat > "$deb/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
    # Raw Ethernet (AF_PACKET) for CommTest's Profinet tab, without root
    if command -v setcap >/dev/null 2>&1; then
        setcap cap_net_raw+ep /usr/bin/rhubarbpi-commtest || \
            echo "rhubarbpi-commtest: could not set CAP_NET_RAW; for Profinet run: sudo setcap cap_net_raw+ep /usr/bin/rhubarbpi-commtest" >&2
    else
        echo "rhubarbpi-commtest: setcap is missing (package libcap2-bin); for Profinet run: sudo setcap cap_net_raw+ep /usr/bin/rhubarbpi-commtest" >&2
    fi
fi
exit 0
EOF
chmod 755 "$deb/DEBIAN/postinst"
# Debian's triggers refresh the menu, icon and MIME caches on install
dpkg-deb --root-owner-group --build "$deb" "$OUT/${APP}_${version}_amd64.deb" >/dev/null
rm -rf "$deb"

# Tarball of the same payload, for those who would rather unpack it themselves
tar -C "$OUT" -czf "$OUT/$APP-$version-linux-x86_64.tar.gz" --owner=0 --group=0 "$APP-$version"
rm -rf "$payload"

cd "$OUT"
sha256sum ./*.run ./*.deb ./*.tar.gz | sed 's| \./| |' > SHA256SUMS
ls -l "$OUT"
cat SHA256SUMS
