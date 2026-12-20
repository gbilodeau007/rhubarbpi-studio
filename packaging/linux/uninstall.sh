#!/bin/sh
# Removes RhubarbPi Studio (and CommTest) installed by install.sh. It is copied to
# <prefix>/share/rhubarbpi-studio/ and removes what that install put down.
# Projects and libraries you made are never touched.
set -eu
APP=rhubarbpi-studio
DATA=$(cd "$(dirname "$0")" && pwd)
SHARE=$(dirname "$DATA")
MANIFEST="$DATA/installed-files"

if [ ! -f "$MANIFEST" ]; then
    echo "Nothing to remove: $MANIFEST is missing." >&2
    exit 1
fi
if [ ! -w "$DATA" ]; then
    echo "This install belongs to root: run it with sudo." >&2
    exit 1
fi

while IFS= read -r f; do
    rm -f "$f"
done < "$MANIFEST"
rm -f "$MANIFEST"
rmdir "$DATA/examples" "$DATA" "$SHARE/doc/$APP" 2>/dev/null || true

command -v update-mime-database >/dev/null 2>&1 && update-mime-database "$SHARE/mime" >/dev/null 2>&1 || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$SHARE/applications" >/dev/null 2>&1 || true
if [ -f "$SHARE/icons/hicolor/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$SHARE/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "RhubarbPi Studio and CommTest removed from $(dirname "$SHARE"). Your projects were not touched."
