#!/usr/bin/env bash
# Deploy SceneForge to a VPS:  ./scripts/deploy_vps.sh root@HOST [ssh options...]
set -euo pipefail
HOST="${1:?usage: deploy_vps.sh user@host}"; shift || true
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Building web UI locally"
(cd frontend && npm run build >/dev/null)

echo "==> Uploading source to $HOST:/opt/sceneforge/src"
ssh "$@" "$HOST" 'mkdir -p /opt/sceneforge/src'
rsync -rlpzc --delete -e "ssh $*" \
  --exclude target --exclude mvp_run --exclude 'frontend/node_modules' \
  --exclude '*.db' --exclude storage --exclude worker_tmp --exclude asset_cache \
  --exclude .git --exclude __pycache__ --exclude '*.pyc' \
  ./ "$HOST:/opt/sceneforge/src/"

echo "==> Installing on server"
ssh "$@" "$HOST" 'bash /opt/sceneforge/src/scripts/vps_bootstrap.sh'
