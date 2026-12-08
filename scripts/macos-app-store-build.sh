#!/usr/bin/env bash
# Build the Mac App Store app and, when signing identities are supplied, a signed pkg.
# Usage: <output dir> <marketing version> <build number> [app identity installer identity]
set -euo pipefail

if [[ "$#" != 3 && "$#" != 5 ]]; then
  echo "Usage: $0 <output dir> <marketing version> <build number> [app identity installer identity]" >&2
  exit 2
fi

repo="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$1"
output="$(cd "$1" && pwd)"
version="$2"
build_number="$3"
bundle_id="${K_DIRSIZE_MAS_BUNDLE_ID:-com.k-lani.directorysize}"
app_identity="${4:--}"
installer_identity="${5:-}"
target="$repo/target"
app="$output/K-LANI DirectorySize.app"
pkg="$output/K-LANI DirectorySize.pkg"
entitlements="$repo/assets/macos/AppStore.entitlements"

if [[ -e "$app" || -L "$app" || -e "$pkg" || -L "$pkg" ]]; then
  echo "Choose an output directory without an existing app or package." >&2
  exit 2
fi

cd "$repo"
export MACOSX_DEPLOYMENT_TARGET=11.0
for triple in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --locked --release -p dirsize-gui --features mac-app-store \
    --target "$triple" --target-dir "$target"
done

stage="$(mktemp -d "$target/store-bundle.XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
xcrun lipo -create \
  "$target/aarch64-apple-darwin/release/k-dirsize-gui" \
  "$target/x86_64-apple-darwin/release/k-dirsize-gui" \
  -output "$stage/k-dirsize-gui"

# Third-party license notices, like every other download (see release.yml).
notices="$stage/notices"
mkdir -p "$notices"
cargo fetch --locked
python3 "$repo/scripts/third-party-licenses.py" > "$notices/THIRD-PARTY-LICENSES.txt"
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$notices/RUST-STD-COPYRIGHT.html"

staged_app="$(NOTICES_DIR="$notices" bash "$repo/scripts/macos-app-bundle.sh" "$stage/k-dirsize-gui" \
  "$version" "$stage" "$bundle_id" "$build_number")"
cp "$repo/assets/macos/PrivacyInfo.xcprivacy" "$repo/assets/macos/Zstandard-Licenses.txt" \
  "$staged_app/Contents/Resources/"
cp "$repo/LICENSE-MIT" "$repo/LICENSE-APACHE" "$staged_app/Contents/Resources/"
plutil -lint "$staged_app/Contents/Info.plist" "$staged_app/Contents/Resources/PrivacyInfo.xcprivacy"
codesign --force --sign "$app_identity" --entitlements "$entitlements" "$staged_app"
codesign --verify --deep --strict "$staged_app"

if [[ -n "$installer_identity" ]]; then
  authority="$(codesign -dv --verbose=4 "$staged_app" 2>&1 | sed -n 's/^Authority=//p')"
  if ! grep -Eq '^(Apple Distribution|Mac App Distribution|3rd Party Mac Developer Application): ' <<< "$authority"; then
    echo "The application was not signed with a Mac App Store distribution identity." >&2
    exit 2
  fi
  productbuild --sign "$installer_identity" --component "$staged_app" /Applications "$stage/store.pkg"
  pkgutil --check-signature "$stage/store.pkg" > "$stage/installer-signature.txt"
  if ! grep -Eq '(Mac Installer Distribution|3rd Party Mac Developer Installer): ' "$stage/installer-signature.txt"; then
    echo "The package was not signed with a Mac Installer Distribution identity." >&2
    exit 2
  fi
  mv -n "$stage/store.pkg" "$pkg"
  test ! -e "$stage/store.pkg"
fi

mv -n "$staged_app" "$app"
test ! -e "$staged_app"
echo "$app"
if [[ -n "$installer_identity" ]]; then
  echo "$pkg"
fi
