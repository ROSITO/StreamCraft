#!/usr/bin/env bash
# Installe StreamCraft.app dans /Applications et lève la quarantaine Gatekeeper.
# FFmpeg est embarqué dans le bundle (plus de dépendance Homebrew obligatoire).
set -euo pipefail

REPO="ROSITO/StreamCraft"
DEST="/Applications/StreamCraft.app"

need_cmd() { command -v "$1" >/dev/null 2>&1; }

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "StreamCraft est une app macOS." >&2
  exit 1
fi

if ! need_cmd curl || ! need_cmd python3; then
  echo "curl et python3 sont requis." >&2
  exit 1
fi

echo "→ Téléchargement de la dernière release GitHub…"
API="https://api.github.com/repos/${REPO}/releases/latest"
ZIP_URL="$(curl -fsSL "$API" | python3 -c '
import json, sys
data = json.load(sys.stdin)
assets = data.get("assets") or []
for asset in assets:
    name = asset.get("name") or ""
    if name.startswith("StreamCraft.app-macos") and name.endswith(".zip"):
        print(asset["browser_download_url"])
        break
else:
    sys.exit("Aucun StreamCraft.app-macos-*.zip dans la dernière release.")
')"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
ZIP="$TMP/StreamCraft.zip"
curl -fL --progress-bar -o "$ZIP" "$ZIP_URL"
ditto -x -k "$ZIP" "$TMP"

APP="$(find "$TMP" -name "StreamCraft.app" -type d -maxdepth 3 | head -n 1)"
if [[ -z "$APP" ]]; then
  echo "StreamCraft.app introuvable dans l’archive." >&2
  exit 1
fi

echo "→ Copie vers $DEST"
rm -rf "$DEST"
ditto "$APP" "$DEST"
xattr -cr "$DEST" 2>/dev/null || true

# Vérification : FFmpeg embarqué (Contents/Helpers), sinon installation vérifiée (SHA-256).
if DOCTOR=$("$DEST/Contents/MacOS/streamcraft" doctor --json 2>/dev/null) && grep -q '"type":"log"' <<<"$DOCTOR"; then
  echo "→ FFmpeg : OK"
else
  echo "→ FFmpeg absent de cette release : installation…"
  "$DEST/Contents/MacOS/streamcraft" doctor --install-ffmpeg --json \
    || echo "⚠ Installation FFmpeg échouée — l’app proposera de réessayer." >&2
fi

echo "StreamCraft est dans Applications. Vous pouvez lancer :"
echo "  open -a StreamCraft"
