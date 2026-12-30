#!/usr/bin/env bash
set -euo pipefail

# Turnkey smoke check for connected RMX3708 (ea53bc0d) device.
# Starts port-forwarding to local renhe-im-server, installs the APK, launches with
# http://127.0.0.1:8080, inspects crashes/logcat, and captures a screenshot.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ADB="${ADB:-$HOME/Library/Android/sdk/platform-tools/adb}"
SERIAL="${DEVICE_SERIAL:-ea53bc0d}"
APK="${1:-$SCRIPT_DIR/dist/renhe-im-debug.apk}"
SERVER_PORT="${SERVER_PORT:-8080}"
SERVER_URL="${SERVER_URL:-http://127.0.0.1:$SERVER_PORT}"
OUT_DIR="${OUT_DIR:-$SCRIPT_DIR/build/smoke}"

if [[ ! -f "$APK" ]]; then
  echo "ERROR: APK not found at $APK. Run ./android/build-apk.sh first." >&2
  exit 1
fi

echo "==> Checking adb devices"
DEVICES="$("$ADB" devices -l)"
echo "$DEVICES"

if ! echo "$DEVICES" | grep -q "^${SERIAL}[[:space:]]*device"; then
  echo "ERROR: Target device $SERIAL (RMX3708) is not connected or unauthorized." >&2
  exit 2
fi

mkdir -p "$OUT_DIR"

echo "==> Setting up adb reverse tcp:$SERVER_PORT tcp:$SERVER_PORT"
"$ADB" -s "$SERIAL" reverse "tcp:$SERVER_PORT" "tcp:$SERVER_PORT"

echo "==> Installing $APK"
"$ADB" -s "$SERIAL" install -r "$APK"

echo "==> Clearing logcat buffer and launching app with server_url=$SERVER_URL"
"$ADB" -s "$SERIAL" logcat -c
"$ADB" -s "$SERIAL" shell am start -W -n app.renheim.client/.MainActivity --es server_url "$SERVER_URL"

sleep 3

echo "==> Checking process and logcat errors"
"$ADB" -s "$SERIAL" shell pidof app.renheim.client
"$ADB" -s "$SERIAL" logcat -d -s AndroidRuntime:E chromium:E System.err:W | tail -n 40 || true

echo "==> Capturing screenshot"
"$ADB" -s "$SERIAL" exec-out screencap -p > "$OUT_DIR/rmx3708-smoke.png"
ls -lh "$OUT_DIR/rmx3708-smoke.png"
