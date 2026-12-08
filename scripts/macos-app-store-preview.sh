#!/usr/bin/env bash
# Build an ad-hoc-signed App Sandbox preview on this Mac.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo"
cargo build --locked -p dirsize-gui --features mac-app-store \
  --target-dir "$repo/target"

output="${1:-$repo/target/macos-app-store}"
app="$(bash "$repo/scripts/macos-app-bundle.sh" "$repo/target/debug/k-dirsize-gui" \
  0.1.0 "$output" com.k-lani.directorysize.storepreview 1)"
codesign --force --sign - --entitlements "$repo/assets/macos/AppStore.entitlements" "$app"
codesign --verify --deep --strict "$app"
echo "$app"
