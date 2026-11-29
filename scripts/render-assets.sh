#!/usr/bin/env bash
# Renders the PNG and ICO files from their SVG sources.
#
# Requires resvg (`cargo install resvg`). The social preview uses the
# Segoe UI font when it is installed and falls back to Arial.
#
# Usage: scripts/render-assets.sh   (from any directory)
set -euo pipefail

cd "$(dirname "$0")/.."
icon=assets/icon

for size in 16 32 48 64 128 256 512; do
  resvg --width "$size" --height "$size" "$icon/sondasql.svg" "$icon/sondasql-$size.png"
done
resvg docs/social-preview.svg docs/social-preview.png

# Multi-size ICO with PNG-compressed entries (Windows Vista and newer).
sizes=(16 32 48 64 128 256)
le16() { printf "\x$(printf %02x $(($1 & 255)))\x$(printf %02x $(($1 >> 8 & 255)))"; }
le32() { le16 $(($1 & 65535)); le16 $(($1 >> 16 & 65535)); }
{
  le16 0
  le16 1
  le16 ${#sizes[@]}
  offset=$((6 + 16 * ${#sizes[@]}))
  for size in "${sizes[@]}"; do
    bytes=$(wc -c < "$icon/sondasql-$size.png")
    dim=$((size % 256))
    printf "\x$(printf %02x $dim)\x$(printf %02x $dim)\x00\x00"
    le16 1
    le16 32
    le32 "$bytes"
    le32 "$offset"
    offset=$((offset + bytes))
  done
  for size in "${sizes[@]}"; do
    cat "$icon/sondasql-$size.png"
  done
} > "$icon/sondasql.ico"

echo "Rendered $icon/sondasql-*.png, $icon/sondasql.ico and docs/social-preview.png"
