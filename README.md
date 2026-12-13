# SceneForge — Rust-Native AI Animation Production Engine

SceneForge is a lightweight, self-hostable AI-controlled 2D & 3D animation production engine built on a **100% Rust backend** (`Axum`, `Tokio`, `SQLx/SQLite`, `rmcp`, `Serde`, `Schemars`), **React + TypeScript + Vite** frontend, **FFmpeg** video assembly, and a constrained **Blender `bpy` execution adapter** driven by a separate remote worker binary (`sceneforge-worker`).

## Architecture

- `crates/sceneforge-core`: `SceneIR` v1.0 schema, project & timeline types, `RendererAdapter` trait.
- `crates/sceneforge-storage`: SQLite + SQLx migrations (13 tables), content-addressed SHA-256 storage, zstd scene cache.
- `crates/sceneforge-compiler`: JSON Schema & semantic validation, shot-level dependency hashing, incremental compilation into typed `RendererOperation`s.
- `crates/sceneforge-assets`: Reusable character/environment/prop/motion library, procedural generation, GLB/SVG/PNG/WAV importers, license provenance.
- `crates/sceneforge-render`: Bounded render scheduler, worker registry & heartbeat recovery watchdog, frame-level retry, `BlenderAdapter`.
- `crates/sceneforge-media`: Bounded FFmpeg assembly, ffprobe verification, procedural WAV ambient score synthesizer, SRT subtitles, final export bundle.
- `crates/sceneforge-mcp`: Shared `ProductionEngine` + Rust MCP server (`rmcp` Streamable HTTP & stdio) exposing all 30 production, specialist, and infrastructure tools + resources + prompts.
- `crates/sceneforge-api`: Axum REST API (`/api/v1/*`), SSE live streams, Bearer + worker authentication, `/mcp` Streamable HTTP mount, static frontend serving.
- `crates/sceneforge-server`: Central VPS coordinator binary.
- `crates/sceneforge-worker`: Remote laptop/GPU Blender worker binary (outbound authenticated registration, heartbeat, job execution, frame validation & upload).
- `blender_adapter/`: Constrained `bpy` execution boundary accepting only validated compiler operations (never arbitrary AI Python).
- `frontend/`: React + TypeScript + Vite production interface.

## Quick Start (Local / VPS + Laptop Worker)

1. Build workspace & frontend:
   ```bash
   cd frontend && npm install && npm run build && cd ..
   cargo build --release
   ```
2. Start the central coordinator:
   ```bash
   ./target/release/sceneforge-server --bind 127.0.0.1:8080
   ```
3. Connect the laptop Blender worker:
   ```bash
   ./target/release/sceneforge-worker --server-url http://127.0.0.1:8080 --blender-bin blender
   ```
4. Connect Claude Code (`.mcp.json`) or Google Antigravity (`docs/mcp-antigravity.json`) via Streamable HTTP (`http://127.0.0.1:8080/mcp`) or stdio (`./target/release/sceneforge-mcp`).

## Production Features (v2.0 completion pass)

- **Execution modes (PRD 5.5)**: `autonomous` dispatches renders immediately; `review_first` requires a `final_rendering` approval; `supervised` requires `storyboard_and_shot_planning`, `preview_and_inspection` and `final_rendering` approvals. Pending approvals are reported by `get_production_status` / `GET /api/v1/projects/{id}/status`, and `continue_production` refuses full dispatch until they are granted (individual `render_shot` previews stay available).
- **Continuity QA (PRD 10.4 & 19.3)**: `validate_scene` reports `CONTINUITY_*` issues: duplicate character identities, teleporting between cuts, unexplained environment/lighting changes within a scene, 180° camera-axis crossings, and characters vanishing without an exit.
- **2D production (PRD 15)**: create a production with `"dimension": "mode2d"` (or `"hybrid"`). The engine generates deterministic, bone-parented cutout puppets (torso → head/arms/legs, head → hair/eyes/mouth) with action keyframes (walk, run, jump, wave, dance, sit, flute, look up, idle…), frame-by-frame blinks, expressions and lip-flap, plus layered painted backgrounds from the environment preset. The Blender adapter replays them with Grease Pencil v3 and an orthographic 2D camera (pan / push-in / crane / handheld).
- **Short-lived worker credentials (PRD 24)**: worker tokens expire after 15 minutes without a heartbeat (each heartbeat slides the expiry forward). Workers re-register automatically with the API token when theirs expires. A worker can only heartbeat and claim jobs as itself.
- **Reproducibility**: every compiled SceneIR is snapshotted as `storage/projects/<id>/sceneir/<sha256>.json` (plus `current.json`). Final assembly uses renders whose dependency hash matches the current SceneIR, so revisions never ship stale shots.
- **Streaming uploads**: `.blend` uploads stream to disk on both worker and server, and zstd/gzip-compressed `.blend` files (Blender 5.x default) are accepted.
- **JSON Schemas**: `sceneforge-server --export-schemas schemas` writes `sceneir`, `compiled_scene`, `validation_report`, `production_status` and `qa_finding` schemas (pre-generated in `schemas/`).

## End-to-end MVP run

```bash
./scripts/run_mvp_demo.sh            # draft profile, 15 s, 4 shots, real Blender + FFmpeg
SCENEFORGE_MVP_PROFILE=preview ./scripts/run_mvp_demo.sh
```
# scenes-forge
