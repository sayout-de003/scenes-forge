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

## Photoreal production (v2.1 realism pass)

Hollywood-grade output comes from **professional assets + physically based rendering**. SceneForge automates both; the procedural primitives remain only as a fallback.

| Area | What SceneForge does |
|------|----------------------|
| **Assets** | Content-addressed, SHA-256-verified bundles under `storage/assets/bundles/<id>/`. Workers download and cache them automatically (`--asset-cache`) through an authenticated endpoint that serves only manifest-listed files. |
| **Poly Haven (CC0)** | `search_polyhaven_assets` / `import_polyhaven_asset` for HDRIs, PBR texture sets (diffuse, roughness, normal, displacement, AO) and scanned models. |
| **Any source** | `import_asset_from_url` (a licence declaration is mandatory) or `import_uploaded_asset_files` (files copied into `storage/uploads/`). Formats: GLB/glTF/FBX/BLEND/OBJ/USD, HDR/EXR, PNG/JPG, WAV/MP3/OGG/FLAC. |
| **Characters** | `assign_character_model` swaps a stand-in for a rigged model (Mixamo, Ready Player Me, Character Creator, MPFB, VRoid, Rigify, Unreal). Bones are auto-mapped to canonical humanoid roles; the model is height-normalised and grounded; props attach to the mapped hand bone. |
| **Animation** | A procedural motion library authored in armature space plays correctly on any mapped rig. Motion-capture clips (`ShotAnimationIR.motion`) play via the NLA when rigs match, or are retargeted with world-space constraints and baked. |
| **Faces & lip-sync** | `apply_facial` drives ARKit-52 blendshapes or Oculus visemes (jaw-bone fallback): expressions with blends, seeded natural blinks and frame-accurate Rhubarb visemes. |
| **Voice** | `add_dialogue` + `prepare_dialogue`: local **Piper** neural TTS (or a recorded WAV asset), **Rhubarb Lip Sync** cues (amplitude fallback), automatic subtitles, and 2D mouths regenerated from the cues. |
| **Mix** | All music, SFX and dialogue tracks are placed at their offsets. Music ducks under dialogue (sidechain compression) and the master is loudness-normalised to -16 LUFS. |
| **Environments** | HDRI image-based lighting with rotation, a PBR-textured displaced terrain, seeded collection-instanced scatter that keeps the hero mark and camera corridor clear, placed set pieces, and HDRI-aware lighting with volumetric atmosphere. `enhance_production_realism` picks and imports all of this per environment automatically. |
| **VFX** | Mantaflow gas simulation for fire, smoke, explosions, torches and campfires (blackbody volumes, flickering fire light), baked per shot. Also: particle magic with vortex/turbulence, sparks, embers, refractive rain, snow, dust and fireflies, splashes, ground-hugging volumetric fog, branching lightning with flashes, fresnel energy shields and beams, and rigid-body destruction. Quality scales with the profile. |
| **Rendering** | Draft/preview use Eevee with ray tracing. Standard/cinematic use Cycles path tracing (256/1024 spp) with adaptive sampling, OpenImageDenoise/OptiX, light tree, motion blur, AgX grading, and a compositor adding bloom and lens dispersion. GPU backends (OptiX/CUDA/HIP/Metal/oneAPI) are auto-detected; use `--cpu-only` / `SCENEFORGE_CPU_ONLY=1` on GPU-less machines. |
| **Measured QA** | `inspect_render` decodes stored frames and reports black, under/over-exposed, flat or flickering shots. It also returns in-Blender geometric checks: subject out of frame, too small, occluded, below ground, or camera inside a mesh. Each finding includes a suggested SceneIR fix. |

### Video format: YouTube 16:9 or Shorts 9:16

Choose at creation (`"video_format": "landscape"` or `"portrait"`; aliases `youtube`/`16:9`, `shorts`/`9:16`), or switch later with the `set_video_format` tool, `POST /api/v1/projects/{id}/video-format` or the web app buttons.

| Format | Resolution | Fast CPU |
|--------|-----------|----------|
| `landscape` | 1920×1080 | 854×480 |
| `portrait` | 1080×1920 | 480×854 |

Portrait reframes automatically. 3D cameras switch to a vertical field of view and re-centre or pull back so the whole cast fits the narrow frame. The 2D camera, background height and cast spacing switch to vertical layouts. Switching format re-renders every shot.

### Fast CPU profile (`render_profile: "fast_cpu"`)

Built for GPU-less servers. **Target: a 1-minute video in about 20–25 minutes on a 4–8 core CPU.**

- Renders every 2nd frame of the 24 fps timeline. Assembly holds each frame twice, so timing, audio and lip-sync stay exact (motion looks like animation "on twos").
- Output is at most 480p, at 8 samples with OpenImageDenoise. Cycles uses 2 light bounces, caps textures at 1k, keeps scene data loaded between frames (persistent data), and skips the compositor.
- Fire, smoke and explosions become simulation-free embers, sparks and flickering lights. Volumetric fog is skipped, and scatter density drops to about 40%.
- Workers log per-frame time and ETA (`[sceneforge] frame N … avg … eta …`), so you can check the real speed of your machine.

Heavier scenes (many characters, dense forests, imported 4k assets) will be slower. Use the ETA log to see the actual speed.

### Optional voice tools (server)

```bash
# Piper TTS: https://github.com/rhasspy/piper (binary + .onnx voices)
export SCENEFORGE_PIPER_BIN=/opt/piper/piper
export SCENEFORGE_PIPER_VOICES=/opt/piper/voices   # en_US-lessac-high.onnx + .onnx.json, ...
# Rhubarb Lip Sync: https://github.com/DanielSWolf/rhubarb-lip-sync
export SCENEFORGE_RHUBARB_BIN=/opt/rhubarb/rhubarb
```
Both run locally on the CPU (no API keys), one at a time, with a 3-minute timeout. `get_voice_tools_status` reports what is installed.

### Recommended photoreal workflow (Claude Code)

1. `create_production` with `render_profile: "preview"` to block the film quickly.
2. `enhance_production_realism` with `render_profile: "standard"` (or `"cinematic"` for final).
3. Import rigged characters and call `assign_character_model`. Optionally add mocap clips via `generate_animation.motion`.
4. `add_dialogue`, then `prepare_dialogue`.
5. `render_shot` / `continue_production`, then `inspect_render`. Apply the suggested fixes with `revise_production` and re-render only the affected shots.
6. `export_production`.

> **Hardware:** Cycles at 1080p and 256–1024 spp needs a GPU worker for practical turnaround (minutes per frame on CPU). Run the worker on any GPU machine or a rented cloud GPU; the 8 GB VPS only coordinates.

## End-to-end MVP run

```bash
./scripts/run_mvp_demo.sh            # draft profile, 15 s, 4 shots, real Blender + FFmpeg
SCENEFORGE_MVP_PROFILE=preview ./scripts/run_mvp_demo.sh
```
# scenes-forge
