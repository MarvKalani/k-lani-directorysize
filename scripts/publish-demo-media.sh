#!/usr/bin/env bash
set -euo pipefail

# Lädt die lokalen README-Demo-GIFs in ein dauerhaftes GitHub-Release (`media`) hoch,
# damit sie im GitHub-README sofort angezeigt werden, ohne die Git-Historie aufzublähen.
#
# Voraussetzung: `gh auth status` ist angemeldet und das Repository existiert auf GitHub.
# Verwendung:    ./scripts/publish-demo-media.sh

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="${GITHUB_REPOSITORY:-MarvKalani/k-lani-directorysize}"
TAG="media"

shopt -s nullglob
GIFS=("$ROOT_DIR"/assets/demo/*.gif)
if [ ${#GIFS[@]} -eq 0 ]; then
    echo "Keine GIFs unter $ROOT_DIR/assets/demo/ gefunden." >&2
    exit 1
fi

if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
    gh release upload "$TAG" "${GIFS[@]}" --clobber -R "$REPO"
else
    gh release create "$TAG" "${GIFS[@]}" \
        -R "$REPO" \
        --title "Demo Media" \
        --notes "README demo GIFs (kept outside Git history so clones stay tiny)." \
        --prerelease
fi

echo "Fertig! Die Demo-GIFs sind nun unter https://github.com/$REPO/releases/download/$TAG/ erreichbar."
