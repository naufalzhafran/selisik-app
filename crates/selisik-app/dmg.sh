#!/bin/bash
# Puts the packaged macOS app in a disk image, with a link to Applications.
# The packager can do this too, but it downloads a script that drives Finder.
set -euo pipefail
cd "$(dirname "$0")/../../target/packages"
name="Selisik Native"
version=$(plutil -extract CFBundleShortVersionString raw "$name.app/Contents/Info.plist")
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
cp -R "$name.app" "$folder/"
ln -s /Applications "$folder/Applications"
file="${name}_${version}_$(uname -m).dmg"
hdiutil create -quiet -ov -volname "$name" -srcfolder "$folder" -format UDZO "$file"
echo "$PWD/$file"
