#!/bin/sh
# Make Localwi.app from a built program and zip it the way the updater expects.
#
#   packaging/macos/bundle.sh <localwi program> <version> <output folder>
#
# Writes <output>/Localwi.app and <output>/localwi-<version>-macos-arm64.zip (Localwi.app at
# the top of the zip). Run on macOS, from app/. The app is signed ad hoc (codesign -s -): Apple
# silicon only runs signed programs, and Localwi has no Developer ID yet, so the first time
# people open it with right click > Open (see TESTING.md).
set -eu

exe=$1
version=$2
out=$3
here=$(cd "$(dirname "$0")" && pwd)
app="$out/Localwi.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/locales"
cp "$exe" "$app/Contents/MacOS/localwi"
chmod 755 "$app/Contents/MacOS/localwi"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp locales/*.json "$app/Contents/Resources/locales/"

# The icon: localwi-1024.png (the logo on macOS's rounded plate, rendered from
# assets/icons/svg/app-macos.svg by tools/render-icons) scaled down to the sizes macOS
# asks for.
work=$(mktemp -d)
cp "$here/localwi-1024.png" "$work/logo.png"
set=$work/localwi.iconset
mkdir "$set"
for s in 16 32 128 256; do
  sips -z $s $s "$work/logo.png" --out "$set/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$work/logo.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set" -o "$app/Contents/Resources/localwi.icns"
rm -rf "$work"

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

zip="$out/localwi-$version-macos-arm64.zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
echo "made $app and $zip"
