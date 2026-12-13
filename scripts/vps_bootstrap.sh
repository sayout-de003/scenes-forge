#!/usr/bin/env bash
# SceneForge VPS installer (runs ON the server as root).
# Everything lives in /opt/sceneforge; runs as the unprivileged `sceneforge`
# user under systemd. Re-running is safe (idempotent upgrade).
set -euo pipefail

BASE=/opt/sceneforge
SRC=$BASE/src
PORT="${SCENEFORGE_PORT:-8080}"
ENV_FILE=/etc/sceneforge.env

log() { echo -e "\n==> $*"; }

log "Installing system packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq build-essential pkg-config libssl-dev ffmpeg curl ca-certificates xz-utils \
  libxrender1 libxi6 libxkbcommon0 libsm6 libxxf86vm1 libgl1 libegl1 libxfixes3 libxrandr2 libx11-6 \
  libgomp1 >/dev/null

log "Creating service user and folders"
id sceneforge >/dev/null 2>&1 || useradd --system --home "$BASE" --shell /usr/sbin/nologin sceneforge
mkdir -p "$BASE"/{data,storage,storage/uploads,worker,asset_cache,bin}

log "Installing Rust toolchain (if missing)"
export RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
if [ ! -x /opt/cargo/bin/cargo ]; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path >/dev/null
fi
export PATH=/opt/cargo/bin:$PATH

log "Building SceneForge (release; first build takes ~5-10 min)"
cd "$SRC"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" cargo build --release -p sceneforge-server -p sceneforge-worker -p sceneforge-mcp
install -m 0755 target/release/sceneforge-server target/release/sceneforge-worker target/release/sceneforge-mcp "$BASE/bin/"
rm -rf "$BASE/frontend" "$BASE/blender_adapter"
cp -r "$SRC/frontend/dist" "$BASE/frontend"
cp -r "$SRC/blender_adapter" "$BASE/blender_adapter"

log "Installing Blender (latest official Linux build, CPU rendering)"
if [ ! -x "$BASE/blender/blender" ]; then
  REL=$(curl -fsSL https://download.blender.org/release/ | grep -oE 'Blender[0-9]+\.[0-9]+/' | sort -V | uniq | tail -1)
  TARBALL=$(curl -fsSL "https://download.blender.org/release/$REL" | grep -oE 'blender-[0-9.]+-linux-x64\.tar\.xz' | sort -V | uniq | tail -1)
  echo "    $REL$TARBALL"
  curl -fsSL "https://download.blender.org/release/$REL$TARBALL" -o /tmp/blender.tar.xz
  rm -rf "$BASE/blender" && mkdir -p "$BASE/blender"
  tar -xJf /tmp/blender.tar.xz -C "$BASE/blender" --strip-components=1
  rm -f /tmp/blender.tar.xz
fi
"$BASE/blender/blender" -b --version | head -1

log "Writing configuration ($ENV_FILE)"
if [ -f "$ENV_FILE" ] && grep -q '^SCENEFORGE_API_TOKEN=' "$ENV_FILE"; then
  TOKEN=$(grep '^SCENEFORGE_API_TOKEN=' "$ENV_FILE" | cut -d= -f2-)
else
  TOKEN="sf_$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
fi
# Pick a free port if the requested one is already taken by another service.
if ss -tlnH "sport = :$PORT" | grep -q . && ! systemctl is-active --quiet sceneforge-server; then
  for p in 18080 28080 38080; do ss -tlnH "sport = :$p" | grep -q . || { PORT=$p; break; }; done
fi
# Public addresses allowed to reach /mcp (plus any SCENEFORGE_EXTRA_HOSTS, e.g. a domain).
PUBLIC_IP=$(curl -fsS -m 5 https://api.ipify.org 2>/dev/null || hostname -I | awk '{print $1}')
SSLIP_HOST="${PUBLIC_IP//./-}.sslip.io"   # HTTPS name for the bare IP (no DNS setup needed)
PUBLIC_HOSTS="$PUBLIC_IP,$PUBLIC_IP:$PORT,$SSLIP_HOST${SCENEFORGE_EXTRA_HOSTS:+,$SCENEFORGE_EXTRA_HOSTS}"
cat > "$ENV_FILE" <<EOF
SCENEFORGE_BIND=0.0.0.0:$PORT
SCENEFORGE_API_TOKEN=$TOKEN
SCENEFORGE_DATABASE_URL=sqlite://$BASE/data/sceneforge.db
SCENEFORGE_STORAGE_ROOT=$BASE/storage
SCENEFORGE_FRONTEND_DIST=$BASE/frontend
SCENEFORGE_ALLOWED_HOSTS=$PUBLIC_HOSTS
SCENEFORGE_SERVER_URL=http://127.0.0.1:$PORT
SCENEFORGE_WORKER_NAME=vps-cpu-worker
SCENEFORGE_BLENDER_BIN=$BASE/blender/blender
SCENEFORGE_ADAPTER_SCRIPT=$BASE/blender_adapter/scene_executor.py
SCENEFORGE_WORK_DIR=$BASE/worker
SCENEFORGE_ASSET_CACHE=$BASE/asset_cache
SCENEFORGE_CPU_ONLY=1
RUST_LOG=info
EOF
chmod 600 "$ENV_FILE"
chown -R sceneforge:sceneforge "$BASE"/{data,storage,worker,asset_cache}

log "Installing systemd services"
cat > /etc/systemd/system/sceneforge-server.service <<EOF
[Unit]
Description=SceneForge server (API, MCP, web UI)
After=network-online.target
Wants=network-online.target

[Service]
User=sceneforge
EnvironmentFile=$ENV_FILE
WorkingDirectory=$BASE
ExecStart=$BASE/bin/sceneforge-server
Restart=always
RestartSec=3
MemoryMax=1500M
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=$BASE/data $BASE/storage
PrivateTmp=true

[Install]
WantedBy=multi-user.target
EOF

cat > /etc/systemd/system/sceneforge-worker.service <<EOF
[Unit]
Description=SceneForge CPU render worker (Blender)
After=sceneforge-server.service
Requires=sceneforge-server.service

[Service]
User=sceneforge
EnvironmentFile=$ENV_FILE
WorkingDirectory=$BASE
ExecStart=$BASE/bin/sceneforge-worker
Restart=always
RestartSec=5
# Keep the VPS responsive: lower priority and a memory ceiling for Blender.
Nice=10
MemoryMax=5G
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=$BASE/worker $BASE/asset_cache
PrivateTmp=true
Environment=HOME=$BASE/worker

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now sceneforge-server sceneforge-worker
systemctl restart sceneforge-server sceneforge-worker

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  log "Opening firewall port $PORT"
  ufw allow "$PORT/tcp" >/dev/null
fi

sleep 3
curl -fsS "http://127.0.0.1:$PORT/health" && echo
systemctl --no-pager --lines=0 status sceneforge-server sceneforge-worker | grep -E "Active:|●"
echo "SCENEFORGE_PORT=$PORT"
echo "SCENEFORGE_TOKEN=$TOKEN"
