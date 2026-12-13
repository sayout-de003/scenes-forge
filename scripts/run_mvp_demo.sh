#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PORT="${SCENEFORGE_PORT:-18080}"
BASE_URL="http://127.0.0.1:${PORT}"
DATA_DIR="${ROOT_DIR}/mvp_run"
rm -rf "$DATA_DIR"
mkdir -p "$DATA_DIR/storage" "$DATA_DIR/worker_tmp"

SERVER_BIN="./target/release/sceneforge-server"
WORKER_BIN="./target/release/sceneforge-worker"

if [[ ! -x "$SERVER_BIN" || ! -x "$WORKER_BIN" ]]; then
  echo "Building release binaries..."
  cargo build --release -p sceneforge-server -p sceneforge-worker
fi

echo "[1/6] Starting sceneforge-server on ${BASE_URL}..."
"$SERVER_BIN" \
  --bind "127.0.0.1:${PORT}" \
  --database-url "sqlite://${DATA_DIR}/sceneforge.db" \
  --storage-root "${DATA_DIR}/storage" \
  --frontend-dist "${ROOT_DIR}/frontend/dist" \
  >"${DATA_DIR}/server.log" 2>&1 &
SERVER_PID=$!

cleanup() {
  kill "$SERVER_PID" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 30); do
  if curl -fsS "${BASE_URL}/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.5
done
curl -fsS "${BASE_URL}/health"
echo ""

echo "[2/6] Initializing MCP Streamable HTTP session..."
SESSION_ID=$(curl -fsS -D - -o /dev/null \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"mvp-verifier","version":"1.0"}}}' \
  "${BASE_URL}/mcp" | awk -F': ' 'tolower($1)=="mcp-session-id"{gsub(/\r/,"",$2); print $2}')

echo "MCP Session ID: ${SESSION_ID}"

curl -fsS -o /dev/null \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "mcp-session-id: ${SESSION_ID}" \
  -d '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  "${BASE_URL}/mcp"

echo "[3/6] Calling MCP create_production for 15-second MVP cinematic..."
PROFILE="${SCENEFORGE_MVP_PROFILE:-draft}"
CREATE_RESP=$(curl -fsS \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "mcp-session-id: ${SESSION_ID}" \
  -d "{
    \"jsonrpc\": \"2.0\",
    \"id\": 2,
    \"method\": \"tools/call\",
    \"params\": {
      \"name\": \"create_production\",
      \"arguments\": {
        \"title\": \"Ancient Forest Awakening\",
        \"creative_prompt\": \"Create a stylized young warrior standing in an ancient forest. The camera slowly moves towards the warrior. The warrior looks towards the sky as magical glowing particles appear around them. A giant mythical creature emerges in the background.\",
        \"duration_seconds\": 15,
        \"render_profile\": \"${PROFILE}\",
        \"auto_submit_render\": true
      }
    }
  }" \
  "${BASE_URL}/mcp")

PROJECT_ID=$(echo "$CREATE_RESP" | grep -oE 'proj_[a-f0-9]+' | head -n 1)
echo "Created Project ID: ${PROJECT_ID}"

echo "[4/6] Running sceneforge-worker (Blender CLI + bpy adapter) for 4 shots..."
"$WORKER_BIN" \
  --server-url "$BASE_URL" \
  --worker-name "local-mac-blender" \
  --blender-bin blender \
  --adapter-script "${ROOT_DIR}/blender_adapter/scene_executor.py" \
  --work-dir "${DATA_DIR}/worker_tmp" \
  --max-jobs 4

echo "[5/6] Calling MCP assemble_video (FFmpeg MP4 + audio)..."
# Long renders outlive idle MCP sessions: open a fresh one for assembly.
SESSION_ID=$(curl -fsS -D - -o /dev/null \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"mvp-verifier","version":"1.0"}}}' \
  "${BASE_URL}/mcp" | awk -F': ' 'tolower($1)=="mcp-session-id"{gsub(/\r/,"",$2); print $2}')
curl -fsS -o /dev/null \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "mcp-session-id: ${SESSION_ID}" \
  -d '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  "${BASE_URL}/mcp"
ASSEMBLE_RESP=$(curl -fsS \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "mcp-session-id: ${SESSION_ID}" \
  -d "{
    \"jsonrpc\": \"2.0\",
    \"id\": 3,
    \"method\": \"tools/call\",
    \"params\": {
      \"name\": \"assemble_video\",
      \"arguments\": {
        \"project_id\": \"${PROJECT_ID}\",
        \"format\": \"mp4\"
      }
    }
  }" \
  "${BASE_URL}/mcp")

echo "[6/6] Verifying deliverables..."
MP4_PATH="${DATA_DIR}/storage/projects/${PROJECT_ID}/exports/final_production.mp4"
ls -lh "$MP4_PATH"
ls -lh "${DATA_DIR}/storage/projects/${PROJECT_ID}/shots/"
ls -lh "${DATA_DIR}/storage/projects/${PROJECT_ID}/exports/"
ffprobe -v error -show_entries format=duration,size -show_entries stream=codec_type,codec_name,width,height,nb_frames -of default=noprint_wrappers=1 "$MP4_PATH"
echo "MVP 15-second production completed successfully at: ${MP4_PATH}"
