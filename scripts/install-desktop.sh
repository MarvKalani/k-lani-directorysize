#!/usr/bin/env bash
set -euo pipefail

# Registriert das SVG-Icon + .desktop-Datei unter ~/.local/share (XDG-Standard)
# und KOPIERT die fertigen Release-Binaries physisch nach ~/.local/bin/
# (kein Symlink auf target/release/ -> du kannst `target/` jederzeit gefahrlos löschen!).

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
BIN_DIR="$HOME/.local/bin"

mkdir -p "$ICON_DIR" "$APP_DIR" "$BIN_DIR"

cp "$ROOT_DIR/assets/favicon.svg" "$ICON_DIR/k-dirsize.svg"

if [ -x "$ROOT_DIR/target/release/k-dirsize" ]; then
    install -m 755 "$ROOT_DIR/target/release/k-dirsize" "$BIN_DIR/.k-dirsize.tmp"
    mv -f "$BIN_DIR/.k-dirsize.tmp" "$BIN_DIR/k-dirsize"
fi
if [ -x "$ROOT_DIR/target/release/k-dirsize-gui" ]; then
    install -m 755 "$ROOT_DIR/target/release/k-dirsize-gui" "$BIN_DIR/.k-dirsize-gui.tmp"
    mv -f "$BIN_DIR/.k-dirsize-gui.tmp" "$BIN_DIR/k-dirsize-gui"
fi
# Alten generischen `dirsize`-Symlink sauber entfernen
rm -f "$BIN_DIR/dirsize"

cat > "$APP_DIR/k-dirsize.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=K-LANI DirectorySize
GenericName=Disk Usage Analyzer
GenericName[de]=Speicherplatz-Analyse
Comment=Fast, modular open-source disk usage analyzer in Rust
Comment[de]=Schnelle, modulare Open-Source-Speicheranalyse in Rust
Exec="$BIN_DIR/k-dirsize" %f
Icon=$ICON_DIR/k-dirsize.svg
Terminal=false
Categories=System;Filesystem;
MimeType=inode/directory;
Keywords=disk;space;treesize;baobab;storage;dirsize;k-dirsize;
StartupWMClass=k-dirsize
EOF

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" 2>/dev/null || true
fi

echo "Installiert (physische Kopien, unabhängig von target/):"
echo "  Icon:    $ICON_DIR/k-dirsize.svg"
echo "  Desktop: $APP_DIR/k-dirsize.desktop"
echo "  Binaries: $BIN_DIR/k-dirsize & $BIN_DIR/k-dirsize-gui"
