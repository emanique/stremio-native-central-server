#!/usr/bin/env bash
# Removes the server. The cache and the settings stay, unless --purge is given.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run it with sudo" >&2; exit 1; }
systemctl disable --now stremio-central-server 2>/dev/null || true
rm -f /etc/systemd/system/stremio-central-server.service
systemctl disable --now stremio-central-update.path 2>/dev/null || true
rm -f /etc/systemd/system/stremio-central-update.service /etc/systemd/system/stremio-central-update.path
systemctl daemon-reload
rm -rf /opt/stremio-central-server
if [ "${1:-}" = --purge ]; then
  rm -rf /var/lib/stremio-central-server /etc/default/stremio-central-server
  userdel stremio-central 2>/dev/null || true
  echo "Removed, with its cache and settings."
else
  echo "Removed. Cache and settings kept in /var/lib/stremio-central-server (--purge deletes them)."
fi
