#!/usr/bin/env bash
set -euo pipefail

# Offline, zero-dependency APK builder using JDK 17+ and Android SDK build-tools 35.0.0.
# Reuses the exact `web/dist` bundle with zero UI rewrite.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
APP_DIR="$SCRIPT_DIR/app/src/main"
BUILD_DIR="$SCRIPT_DIR/build/apk-work"
DIST_DIR="$SCRIPT_DIR/dist"
OUT_APK="$DIST_DIR/renhe-im-debug.apk"

# Locate JDK
if [[ -z "${JAVA_HOME:-}" ]]; then
  for candidate in \
    "/Library/Java/JavaVirtualMachines/temurin-17.jdk/Contents/Home" \
    "$HOME/Library/Java/JavaVirtualMachines/temurin-21.jdk/Contents/Home" \
    "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home" \
    "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home"; do
    if [[ -x "$candidate/bin/javac" ]]; then
      JAVA_HOME="$candidate"
      break
    fi
  done
fi
if [[ -z "${JAVA_HOME:-}" || ! -x "$JAVA_HOME/bin/javac" ]]; then
  echo "ERROR: JAVA_HOME with javac not found. Set JAVA_HOME to JDK 17+." >&2
  exit 1
fi
export JAVA_HOME

# Locate Android SDK
ANDROID_SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
BUILD_TOOLS_VER="${ANDROID_BUILD_TOOLS:-35.0.0}"
PLATFORM_VER="${ANDROID_PLATFORM:-android-35}"

BUILD_TOOLS="$ANDROID_SDK/build-tools/$BUILD_TOOLS_VER"
ANDROID_JAR="$ANDROID_SDK/platforms/$PLATFORM_VER/android.jar"

for tool in "$BUILD_TOOLS/aapt2" "$BUILD_TOOLS/d8" "$BUILD_TOOLS/zipalign" "$BUILD_TOOLS/apksigner" "$ANDROID_JAR"; do
  if [[ ! -e "$tool" ]]; then
    echo "ERROR: Missing Android SDK component: $tool" >&2
    exit 1
  fi
done

# 1. Sync latest web/dist assets verbatim
"$SCRIPT_DIR/sync-web.sh"

# 1.5 Security guardrail: ensure launch server_url Intent extra stays gated on isDebuggable()
if ! grep -A 4 "private boolean applyLaunchServerExtra" "$APP_DIR/java/app/renheim/client/MainActivity.java" | grep -q "!isDebuggable()"; then
  echo "ERROR: applyLaunchServerExtra must remain gated on isDebuggable()." >&2
  exit 1
fi

# 2. Clean work directory
rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR/compiled-res" "$BUILD_DIR/gen" "$BUILD_DIR/classes" "$BUILD_DIR/dex" "$DIST_DIR"

# 3. Compile Android resources
"$BUILD_TOOLS/aapt2" compile \
  --dir "$APP_DIR/res" \
  -o "$BUILD_DIR/compiled-res.zip"

# 4. Link resources, AndroidManifest.xml, and assets/web -> unsigned APK + R.java
# Keep source AndroidManifest.xml AGP-8 clean (no package attr); inject package for standalone aapt2.
sed 's|<manifest |<manifest package="app.renheim.client" |' "$APP_DIR/AndroidManifest.xml" > "$BUILD_DIR/AndroidManifest.xml"
"$BUILD_TOOLS/aapt2" link \
  -I "$ANDROID_JAR" \
  --manifest "$BUILD_DIR/AndroidManifest.xml" \
  -A "$APP_DIR/assets" \
  --java "$BUILD_DIR/gen" \
  --min-sdk-version 26 \
  --target-sdk-version 35 \
  --version-code 1 \
  --version-name "0.1.0" \
  --debug-mode \
  -o "$BUILD_DIR/unaligned-no-dex.apk" \
  "$BUILD_DIR/compiled-res.zip"

# 5. Compile Java sources (zero external runtime libraries; quote paths for spaces)
JAVA_SOURCES=()
while IFS= read -r -d '' f; do
  JAVA_SOURCES+=("$f")
done < <(find "$APP_DIR/java" "$BUILD_DIR/gen" -name "*.java" -print0)
"$JAVA_HOME/bin/javac" \
  -source 17 \
  -target 17 \
  -encoding UTF-8 \
  -classpath "$ANDROID_JAR" \
  -d "$BUILD_DIR/classes" \
  "${JAVA_SOURCES[@]}"

# 6. Convert bytecode -> DEX
CLASS_FILES=()
while IFS= read -r -d '' f; do
  CLASS_FILES+=("$f")
done < <(find "$BUILD_DIR/classes" -name "*.class" -print0)
"$BUILD_TOOLS/d8" \
  --release \
  --min-api 26 \
  --lib "$ANDROID_JAR" \
  --output "$BUILD_DIR/dex" \
  "${CLASS_FILES[@]}"

# 7. Package classes.dex into APK
cp "$BUILD_DIR/unaligned-no-dex.apk" "$BUILD_DIR/unaligned.apk"
(cd "$BUILD_DIR/dex" && zip -q -u "$BUILD_DIR/unaligned.apk" classes.dex)

# 8. Zipalign (4-byte page-friendly)
"$BUILD_TOOLS/zipalign" -f -p 4 "$BUILD_DIR/unaligned.apk" "$BUILD_DIR/aligned.apk"

# 9. Generate ephemeral debug keystore (never committed to git) if missing
KEYSTORE="$SCRIPT_DIR/debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
  "$JAVA_HOME/bin/keytool" -genkeypair \
    -v \
    -keystore "$KEYSTORE" \
    -storepass android \
    -keypass android \
    -alias androiddebugkey \
    -keyalg RSA \
    -keysize 2048 \
    -validity 10000 \
    -dname "CN=renhe-im debug,O=renhe-im,C=CN" >/dev/null 2>&1
fi

# 10. Sign APK (v1+v2+v3)
"$BUILD_TOOLS/apksigner" sign \
  --ks "$KEYSTORE" \
  --ks-pass pass:android \
  --key-pass pass:android \
  --ks-key-alias androiddebugkey \
  --out "$OUT_APK" \
  "$BUILD_DIR/aligned.apk"

# 11. Verify APK signature & print metadata
"$BUILD_TOOLS/apksigner" verify --verbose "$OUT_APK" | head -n 12
"$BUILD_TOOLS/aapt2" dump badging "$OUT_APK" | head -n 15
ls -lh "$OUT_APK"
echo "APK built successfully: $OUT_APK"
