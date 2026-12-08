#!/usr/bin/env bash
# Wraps the macOS desktop binary into "K-LANI DirectorySize.app".
#
# Only a real .app passes Gatekeeper on a double-click in Finder; a bare executable is
# rejected ("does not seem to be an app") even when it is signed and notarized, and its
# notarization cannot be stapled for offline checks.
#
# Usage: [NOTICES_DIR=dir] scripts/macos-app-bundle.sh <binary> <version> <output dir> [bundle id] [build number]
set -euo pipefail

bin="$1"
version="$2"
out="$3"
bundle_id="${4:-com.k-lani.directorysize}"
build_number="${5:-$version}"
if [[ ! "$bundle_id" =~ ^[A-Za-z0-9.-]+$ || ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$build_number" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; then
  echo "Invalid bundle identifier or version." >&2
  exit 2
fi
here="$(cd "$(dirname "$0")/.." && pwd)"
app="$out/K-LANI DirectorySize.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/k-dirsize-gui"
chmod +x "$app/Contents/MacOS/k-dirsize-gui"
cp "$here/assets/macos/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
# Third-party license notices (THIRD-PARTY-LICENSES.txt etc.), when the caller has them.
if [ -n "${NOTICES_DIR:-}" ]; then
  cp "$NOTICES_DIR"/* "$app/Contents/Resources/"
fi

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>K-LANI DirectorySize</string>
  <key>CFBundleDisplayName</key><string>K-LANI DirectorySize</string>
  <key>CFBundleIdentifier</key><string>${bundle_id}</string>
  <key>CFBundleExecutable</key><string>k-dirsize-gui</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${build_number}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>© 2026 Marvin Kalani (K-LANI) · MIT OR Apache-2.0 · third-party notices in Resources</string>
</dict>
</plist>
PLIST

printf 'APPL????' > "$app/Contents/PkgInfo"
plutil -lint "$app/Contents/Info.plist" >/dev/null 2>&1 || true
echo "$app"
