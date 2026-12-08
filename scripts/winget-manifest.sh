#!/usr/bin/env bash
# Writes the winget manifests for one GitHub release (portable zip: k-dirsize + k-dirsize-gui).
#
#   scripts/winget-manifest.sh 0.1.2612085 path/to/SHA256SUMS.txt packaging/winget
#
# Result: <outdir>/manifests/k/KLANI/DirectorySize/<version>/*.yaml, the layout of
# github.com/microsoft/winget-pkgs. Check on Windows with `winget validate --manifest <dir>`
# and test with `winget install --manifest <dir>` before opening the pull request there.
set -euo pipefail

version=${1:?version, e.g. 0.1.2612085}
sums=${2:?path to SHA256SUMS.txt of that release}
outdir=${3:?output directory}

id=KLANI.DirectorySize
asset=k-dirsize-windows-x64.zip
repo=https://github.com/MarvKalani/k-lani-directorysize
sha=$(awk -v a="$asset" '$2 == a { print toupper($1) }' "$sums")
[[ $sha =~ ^[0-9A-F]{64}$ ]] || { echo "no SHA-256 for $asset in $sums" >&2; exit 1; }
dir="$outdir/manifests/k/KLANI/DirectorySize/$version"
folder="k-dirsize-v$version-windows-x64"
schema=1.10.0
mkdir -p "$dir"

cat >"$dir/$id.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $schema
EOF

cat >"$dir/$id.installer.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
- RelativeFilePath: $folder\\k-dirsize.exe
  PortableCommandAlias: k-dirsize
- RelativeFilePath: $folder\\k-dirsize-gui.exe
  PortableCommandAlias: k-dirsize-gui
Installers:
- Architecture: x64
  InstallerUrl: $repo/releases/download/v$version/$asset
  InstallerSha256: $sha
ManifestType: installer
ManifestVersion: $schema
EOF

cat >"$dir/$id.locale.en-US.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: K-LANI
PublisherUrl: https://k-lani.com
PublisherSupportUrl: $repo/issues
Author: Marvin Kalani
PackageName: K-LANI DirectorySize
PackageUrl: $repo
License: MIT OR Apache-2.0
LicenseUrl: $repo/blob/main/LICENSE-MIT
ShortDescription: Find what fills your disk - fast folder sizes, live tree, cleanup and two-pane file tools.
Description: |-
  K-LANI DirectorySize shows which folders and files take up the space on a drive.
  It comes as a desktop app (k-dirsize-gui) and a command line and terminal tool (k-dirsize).
  Scans run in parallel and show a live tree that can be paused or stopped; run as administrator
  on a whole NTFS drive, it reads the file table directly.
Moniker: k-dirsize
Tags:
- disk-usage
- disk-space
- folder-size
- cleanup
- tui
- cli
ReleaseNotesUrl: $repo/releases/tag/v$version
ManifestType: defaultLocale
ManifestVersion: $schema
EOF

cat >"$dir/$id.locale.de-DE.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.locale.$schema.schema.json
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: de-DE
Publisher: K-LANI
PackageName: K-LANI DirectorySize
License: MIT OR Apache-2.0
ShortDescription: Zeigt, was die Festplatte füllt - schnelle Ordnergrößen, Live-Baum, Aufräumen und Zwei-Fenster-Dateiwerkzeuge.
ManifestType: locale
ManifestVersion: $schema
EOF

echo "$dir"
