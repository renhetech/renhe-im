#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
SRC_DIST="$ROOT_DIR/web/dist"
DST_ASSETS="$SCRIPT_DIR/app/src/main/assets/web"

if [[ ! -f "$SRC_DIST/index.html" ]]; then
  echo "ERROR: $SRC_DIST/index.html not found. Run 'npm --prefix web run build' first." >&2
  exit 1
fi

rm -rf "$DST_ASSETS"
mkdir -p "$DST_ASSETS"
cp -R "$SRC_DIST/." "$DST_ASSETS/"

echo "Synced $SRC_DIST -> $DST_ASSETS"
ls -la "$DST_ASSETS"
