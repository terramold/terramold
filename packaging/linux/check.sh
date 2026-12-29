#!/usr/bin/env bash
# Checks a built Terramold .deb: the files a desktop needs are in it and the
# app starts at login without opening its window.
# Usage: packaging/linux/check.sh target/linux/terramold_<version>_<arch>.deb
set -euo pipefail

deb="$1"
contents="$(dpkg-deb --contents "$deb")"

for path in \
  ./usr/bin/terramold \
  ./usr/bin/terramold-tray \
  ./usr/share/applications/com.terramold.Terramold.desktop \
  ./etc/xdg/autostart/com.terramold.Terramold.desktop \
  ./usr/share/icons/hicolor/scalable/apps/com.terramold.Terramold.svg \
  ./usr/share/doc/terramold/copyright; do
  grep -q " $path\$" <<<"$contents" || { echo "missing $path" >&2; exit 1; }
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
dpkg-deb --extract "$deb" "$work"

grep -qx 'Exec=terramold-tray' "$work/usr/share/applications/com.terramold.Terramold.desktop" \
  || { echo "the menu entry must open the window" >&2; exit 1; }
grep -qx 'Exec=terramold-tray --background' "$work/etc/xdg/autostart/com.terramold.Terramold.desktop" \
  || { echo "the login entry must stay in the tray" >&2; exit 1; }
"$work/usr/bin/terramold" --help >/dev/null

for field in Package Version Architecture Depends Maintainer Description; do
  dpkg-deb --field "$deb" "$field" | grep -q . || { echo "no $field" >&2; exit 1; }
done
echo "ok: $deb"
