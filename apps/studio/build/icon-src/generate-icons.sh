#!/usr/bin/env bash
# Regenerates every app icon in public/icons/ from selisik-icon.svg.
# macOS only: uses swift + AppKit (render-svg.swift, keeps transparency),
# sips (resize) and iconutil (.icns). Run from anywhere:  bash apps/studio/build/icon-src/generate-icons.sh
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STUDIO="$(cd "$HERE/../.." && pwd)"
SVG="$HERE/selisik-icon.svg"
ICONS="$STUDIO/public/icons"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# 1. Render the SVG at 1024px with a transparent background.
MASTER="$WORK/master.png"
swift "$HERE/render-svg.swift" "$SVG" "$MASTER" 1024

# 2. Linux / generic PNG sizes.
for s in 16 24 32 48 64 96 128 256 512 1024; do
  sips -z "$s" "$s" "$MASTER" --out "$ICONS/png/${s}x${s}.png" >/dev/null
done

# 3. macOS .icns
SET="$WORK/icon.iconset"
mkdir -p "$SET"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" "$MASTER" --out "$SET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z "$d" "$d" "$MASTER" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$ICONS/mac/bk-icon.icns"

# 4. Windows .ico (PNG-compressed entries, Vista+).
python3 - "$ICONS/win/favicon.ico" "$ICONS/png" <<'PY'
import struct, sys, os
out, pngdir = sys.argv[1], sys.argv[2]
sizes = [16, 24, 32, 48, 64, 128, 256]
blobs = [open(os.path.join(pngdir, f"{s}x{s}.png"), "rb").read() for s in sizes]
header = struct.pack("<HHH", 0, 1, len(sizes))
offset = 6 + 16 * len(sizes)
entries = b""
for s, b in zip(sizes, blobs):
    dim = 0 if s >= 256 else s
    entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(b), offset)
    offset += len(b)
with open(out, "wb") as f:
    f.write(header + entries + b"".join(blobs))
PY

# 5. In-app logo (titlebar on Windows/Linux, onboarding notice): same art,
#    cropped to the rounded square so it isn't tiny at ~30px.
sed -e 's#viewBox="0 0 1024 1024" width="1024" height="1024"#viewBox="100 100 824 824"#' \
    "$SVG" > "$STUDIO/src/assets/logo.svg"

echo "Icons regenerated from $SVG"
