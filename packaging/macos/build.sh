#!/usr/bin/env bash
# Builds Terramold.app and a disk image to install it, on macOS.
#
#   packaging/macos/build.sh [version]
#
# The app holds the menu bar app and the agent. Opening it once installs
# the agent as a service and opens the app at every login; nothing needs a
# terminal. Without a Developer ID the app is signed ad hoc, so macOS asks
# people to confirm it the first time (right click, Open).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
version="${1:-0.0.0}"
out="$root/target/macos"
app="$out/Terramold.app"
targets=(aarch64-apple-darwin x86_64-apple-darwin)

[[ "$(uname)" == Darwin ]] || { echo "build.sh runs on macOS" >&2; exit 1; }

for target in "${targets[@]}"; do
  rustup target add "$target" >/dev/null
  cargo build --release --locked --target "$target" \
    --manifest-path "$root/Cargo.toml" -p terramold-service -p terramold-tray
done

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for bin in terramold terramold-tray; do
  lipo -create -output "$app/Contents/MacOS/$bin" \
    "$root/target/aarch64-apple-darwin/release/$bin" \
    "$root/target/x86_64-apple-darwin/release/$bin"
done
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"

# The app icon, drawn from the logo.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
if qlmanage -t -s 1024 -o "$work" "$here/icon.svg" >/dev/null 2>&1; then
  iconset="$work/Terramold.iconset"
  mkdir -p "$iconset"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$work/icon.svg.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$work/icon.svg.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$iconset" -o "$app/Contents/Resources/Terramold.icns"
else
  echo "warning: could not draw the app icon; the app uses the default one" >&2
fi

codesign --force --deep --sign "${TERRAMOLD_SIGNING_IDENTITY:--}" "$app"

# A disk image with the app and a link to Applications.
stage="$work/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$out/Terramold.dmg"
hdiutil create -volname Terramold -srcfolder "$stage" -ov -format UDZO "$out/Terramold.dmg" >/dev/null
echo "$app"
echo "$out/Terramold.dmg"
