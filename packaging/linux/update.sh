#!/usr/bin/env bash
# Run as root by stremio-central-update.service when someone asks for an update in the web player.
# The request only says "now": what is installed is always the latest release of the repository below.
set -Eeuo pipefail

main() {
  local repo=emanique/stremio-native-central-server app=/opt/stremio-central-server
  local request=/var/lib/stremio-central-server/config/stremio-server/update-request
  local out=/run/stremio-central-update latest current name tmp flags quiet=1
  mkdir -p $out
  state() { echo "$*" > $out/status; }
  trap 'state "failed: see journalctl -u stremio-central-update"' ERR
  # An automatic update waits for 10 minutes without anyone watching, as a film may be paused.
  grep -qx auto $request 2>/dev/null && quiet=20
  rm -f $request

  latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest" | sed -n 's#.*/tag/v##p')
  [[ $latest =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
  current=$(cat $app/VERSION)
  if [ "$(printf '%s\n%s\n' "$latest" "$current" | sort -V | tail -1)" = "$current" ]; then rm -f $out/status; return 0; fi

  # Nothing is interrupted: a film being watched or a subtitle being made is waited for (6 hours).
  state waiting
  wait_quiet $quiet || { state "failed: the server was still in use"; return 0; }

  # Someone may have installed it by hand while this was waiting.
  current=$(cat $app/VERSION)
  if [ "$(printf '%s\n%s\n' "$latest" "$current" | sort -V | tail -1)" = "$current" ]; then rm -f $out/status; return 0; fi

  state installing
  tmp=$(mktemp -d)
  name=stremio-central-server-$latest-linux-x86_64
  local from=https://github.com/$repo/releases/download/v$latest
  curl -fsSL --retry 5 -o "$tmp/$name.tar.gz" "$from/$name.tar.gz"
  curl -fsSL --retry 5 -o "$tmp/$name.tar.gz.sha256" "$from/$name.tar.gz.sha256"
  (cd "$tmp" && sha256sum --check --quiet "$name.tar.gz.sha256")
  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  # Someone may have started a film during the download.
  idle || { state waiting; wait_quiet $quiet || { state "failed: the server was still in use"; return 0; }; state installing; }
  # An automatic update that was switched off meanwhile is dropped.
  if [ $quiet != 1 ] && ! curl -fs -m 20 http://127.0.0.1:11470/settings | grep -q '"autoUpdateEnabled":true'; then
    rm -rf "$tmp" $out/status; return 0
  fi
  flags=(--no-drivers)
  [ -x $app/subtitles/venv/bin/python ] || flags+=(--no-subtitles)
  bash "$tmp/$name/install.sh" "${flags[@]}"
  rm -rf "$tmp" $out/status
}

# Up to 6 hours, until the server was idle for $1 checks in a row, 30 seconds apart.
wait_quiet() {
  local i calm=0
  for i in $(seq 720); do
    if idle; then calm=$((calm + 1)); else calm=0; fi
    [ $calm -ge "$1" ] && return 0
    sleep 30
  done
  return 1
}

idle() {
  pgrep -f 'central_subs\.py' >/dev/null && return 1
  local dashboard
  dashboard=$(curl -fs -m 20 http://127.0.0.1:11470/dashboard.json) || return 0
  python3 -c 'import json,sys; d=json.load(sys.stdin); sys.exit(1 if d.get("playing") or d.get("transcoding",{}).get("hlsSessions") else 0)' <<<"$dashboard"
}

# On one line, so that nothing is read from the file after main: the update replaces it.
main; exit
