#!/usr/bin/env bash
# Builds the Terramold .deb for this machine's architecture: the agent, the
# app with its window and tray icon, a menu entry, and a login entry that
# starts the app in the tray. The app keeps the agent running, so nothing
# asks for a terminal.
# Usage: packaging/linux/build.sh  (from the repository root)
set -euo pipefail

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
arch="$(dpkg --print-architecture)"
out="target/linux"
stage="$out/terramold_${version}_${arch}"

cargo build --release --locked -p terramold-service -p terramold-tray

rm -rf "$stage"
install -Dm755 target/release/terramold "$stage/usr/bin/terramold"
install -Dm755 target/release/terramold-tray "$stage/usr/bin/terramold-tray"
install -Dm644 packaging/linux/com.terramold.Terramold.desktop \
  "$stage/usr/share/applications/com.terramold.Terramold.desktop"
install -d "$stage/etc/xdg/autostart"
sed 's/^Exec=terramold-tray$/Exec=terramold-tray --background/' \
  packaging/linux/com.terramold.Terramold.desktop \
  > "$stage/etc/xdg/autostart/com.terramold.Terramold.desktop"
echo 'X-GNOME-Autostart-enabled=true' >> "$stage/etc/xdg/autostart/com.terramold.Terramold.desktop"
install -Dm644 packaging/macos/icon.svg \
  "$stage/usr/share/icons/hicolor/scalable/apps/com.terramold.Terramold.svg"
install -Dm644 LICENSE "$stage/usr/share/doc/terramold/copyright"
install -Dm644 NOTICE "$stage/usr/share/doc/terramold/NOTICE"

size="$(du -sk "$stage/usr" "$stage/etc" | awk '{s+=$1} END {print s}')"
install -d "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: terramold
Version: $version
Architecture: $arch
Maintainer: The Terramold Authors <support@terramold.com>
Installed-Size: $size
Depends: libgtk-3-0, libwebkit2gtk-4.1-0, libayatana-appindicator3-1, libxdo3
Section: utils
Priority: optional
Homepage: https://terramold.com
Description: Terramold workshop for your machines
 Finds the 3D printers, CNC routers and lasers on this computer and its
 network, shows what they are making, and connects them to your
 Terramold account. Runs in the tray and starts at login.
CONTROL

dpkg-deb --root-owner-group --build "$stage" "$out/terramold_${version}_${arch}.deb"
echo "$out/terramold_${version}_${arch}.deb"
