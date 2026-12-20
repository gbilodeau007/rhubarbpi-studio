#!/bin/sh
# Installs RhubarbPi Studio and RhubarbPi CommTest from the folder this script is in.
#
#   ./install.sh              for you only, into ~/.local (no root needed)
#   sudo ./install.sh --system  for everyone, into /usr/local
#   ./install.sh --prefix DIR   into DIR (bin/ and share/ under it)
#   ./install.sh --uninstall    removes it again (add --system or --prefix as when installing)
set -eu

APP=rhubarbpi-studio
CT=rhubarbpi-commtest
HERE=$(cd "$(dirname "$0")" && pwd)

usage() {
    sed -n '2,8s/^# \{0,1\}//p' "$0"
}

prefix=""
system=0
uninstall=0
while [ $# -gt 0 ]; do
    case "$1" in
        --system) system=1 ;;
        --prefix) shift; prefix=${1:?--prefix needs a folder} ;;
        --prefix=*) prefix=${1#--prefix=} ;;
        --uninstall) uninstall=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

if [ -z "$prefix" ]; then
    if [ "$system" = 1 ]; then prefix=/usr/local; else prefix="$HOME/.local"; fi
fi
case "$prefix" in /*) ;; *) prefix="$(pwd)/$prefix" ;; esac

if [ "$system" = 1 ] && [ "$(id -u)" != 0 ]; then
    echo "--system installs for every user and needs root: run it with sudo." >&2
    exit 1
fi

BIN="$prefix/bin"
SHARE="$prefix/share"
DATA="$SHARE/$APP"
MANIFEST="$DATA/installed-files"

refresh_caches() {
    # Best effort: menus and file associations pick the changes up sooner
    command -v update-mime-database >/dev/null 2>&1 && update-mime-database "$SHARE/mime" >/dev/null 2>&1 || true
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$SHARE/applications" >/dev/null 2>&1 || true
    # Only an icon cache that is already there: a new one would hide icons other programs add later
    if [ -f "$SHARE/icons/hicolor/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$SHARE/icons/hicolor" >/dev/null 2>&1 || true
    fi
}

if [ "$uninstall" = 1 ]; then
    if [ ! -f "$DATA/uninstall.sh" ]; then
        echo "RhubarbPi Studio is not installed in $prefix." >&2
        exit 1
    fi
    exec sh "$DATA/uninstall.sh"
fi

if [ ! -x "$HERE/$APP" ]; then
    echo "The program file $HERE/$APP is missing: run this script from the unpacked installer." >&2
    exit 1
fi

# The IDE is built on a recent Linux and needs glibc 2.39 or newer
glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}') || glibc=""
if [ -n "$glibc" ]; then
    oldest=$(printf '%s\n%s\n' "$glibc" 2.39 | sort -V | head -n1)
    if [ "$oldest" != 2.39 ]; then
        echo "Warning: this system has glibc $glibc; RhubarbPi Studio needs 2.39 or newer" >&2
        echo "(Ubuntu 24.04, Debian 13, Fedora 40 or later). It may not start." >&2
    fi
fi

mkdir -p "$DATA"
: > "$MANIFEST.new"

put() { # put SOURCE DEST MODE
    mkdir -p "$(dirname "$2")"
    rm -f "$2"
    cp "$1" "$2"
    chmod "$3" "$2"
    echo "$2" >> "$MANIFEST.new"
}

put "$HERE/$APP" "$BIN/$APP" 755
[ -x "$HERE/$CT" ] && put "$HERE/$CT" "$BIN/$CT" 755
put "$HERE/uninstall.sh" "$DATA/uninstall.sh" 755
for png in "$HERE"/icons/*.png; do
    size=$(basename "$png" .png)
    put "$png" "$SHARE/icons/hicolor/${size}x${size}/apps/$APP.png" 644
done
put "$HERE/$APP.xml" "$SHARE/mime/packages/$APP.xml" 644
put "$HERE/README.md" "$SHARE/doc/$APP/README.md" 644
put "$HERE/LICENSE" "$SHARE/doc/$APP/LICENSE" 644
for ex in "$HERE"/examples/*; do
    [ -f "$ex" ] && put "$ex" "$DATA/examples/$(basename "$ex")" 644
done

# The menu entry starts the program by its full path, so it works even when
# $BIN is not on the desktop session's PATH
mkdir -p "$SHARE/applications"
sed "s|^Exec=$APP |Exec=\"$BIN/$APP\" |" "$HERE/$APP.desktop" > "$SHARE/applications/$APP.desktop"
chmod 644 "$SHARE/applications/$APP.desktop"
echo "$SHARE/applications/$APP.desktop" >> "$MANIFEST.new"
if [ -x "$HERE/$CT" ]; then
    sed "s|^Exec=$CT\$|Exec=\"$BIN/$CT\"|" "$HERE/$CT.desktop" > "$SHARE/applications/$CT.desktop"
    chmod 644 "$SHARE/applications/$CT.desktop"
    echo "$SHARE/applications/$CT.desktop" >> "$MANIFEST.new"
fi

# The uninstaller finds its prefix from where it is installed
mv "$MANIFEST.new" "$MANIFEST"
refresh_caches

echo "RhubarbPi Studio is installed in $prefix."
echo "  Start it from your applications menu, or run: $BIN/$APP"
if [ -x "$HERE/$CT" ]; then
    echo "  RhubarbPi CommTest (Modbus TCP, OPC UA and Profinet test tool): in the menu too, or run: $BIN/$CT"
    echo "  Its Profinet tab needs raw Ethernet for real devices: sudo setcap cap_net_raw+ep \"$BIN/$CT\""
fi
echo "  Example project: $DATA/examples/"
echo "  To remove it: $DATA/uninstall.sh"

case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "  Note: $BIN is not on your PATH, so type the full path above to start it from a terminal." ;;
esac

# The Pico shows up as /dev/ttyACM*, which only members of dialout may open
if [ "$system" = 0 ] && getent group dialout >/dev/null 2>&1 && ! id -nG | tr ' ' '\n' | grep -qx dialout; then
    echo "  To connect to a Pico over USB, add yourself to the dialout group once, then log out and in:"
    echo "      sudo usermod -aG dialout $(id -un)"
fi
