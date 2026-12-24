#!/bin/sh
# Stremio Nativo: put back the local changes that live outside src/.
# Runs before every build and after every pnpm install (package.json), so a reinstall of
# the dependencies cannot bring back the official versions without anyone noticing:
#  1. @stremio/stremio-core-web: the dist built from our core (../core)
#     (MyPlaylist and Central Subtitle add-ons installed from the server, profiles, ...).
#  2. @stremio/stremio-video: Central Subtitle "ao vivo" (patches/patch_video_central_live.py).
set -e
cd "$(dirname "$0")/.."
CORE=${STREMIO_LOCAL_CORE:-../core}
D=$(ls -d node_modules/.pnpm/@stremio+stremio-core-web*/node_modules/@stremio/stremio-core-web 2>/dev/null | head -1)
if [ -z "$D" ]; then echo "apply-local-overrides: stremio-core-web not installed yet"; exit 0; fi
if [ -d "$CORE/stremio-core-web/dist" ]; then
  if ! cmp -s "$CORE/stremio-core-web/dist/stremio_core_web_bg.wasm" "$D/dist/stremio_core_web_bg.wasm" 2>/dev/null; then
    cp -r "$CORE/stremio-core-web/dist/"* "$D/dist/"
    echo "apply-local-overrides: local stremio-core-web copied"
  fi
else
  echo "apply-local-overrides: WARNING no local core-web build in $CORE/stremio-core-web/dist (run npm run build there)" >&2
  exit 1
fi
V=$(readlink -f node_modules/@stremio/stremio-video/src/withHTMLSubtitles/withHTMLSubtitles.js)
python3 patches/patch_video_central_live.py "$V"
echo "apply-local-overrides: OK"
