"""Main constrained Blender execution adapter (PRD Section 4.2 & 16.2).
Executes ONLY validated SceneIR Compiler operations. Never executes arbitrary AI Python.
"""

import argparse
import json
import os
import sys

ADAPTER_DIR = os.path.dirname(os.path.abspath(__file__))
if ADAPTER_DIR not in sys.path:
    sys.path.insert(0, ADAPTER_DIR)

import bpy

from validation import validate_operations_payload
from character_builder import create_character, attach_prop
from environment_builder import create_environment
from animation_executor import apply_animation
from camera_executor import setup_camera
from lighting_executor import setup_lighting
from vfx_executor import create_vfx, bake_simulations
from facial_executor import apply_facial
from grease_pencil_2d import create_2d_layer, finalize_2d, setup_2d_camera
import assets_runtime
import render_setup
import qa_scene


def _clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def _select_available_engine(preferred: str) -> str:
    available = [
        item.identifier
        for item in bpy.context.scene.render.bl_rna.properties["engine"].enum_items
    ]
    if preferred in available:
        return preferred
    for fallback in ("BLENDER_EEVEE_NEXT", "BLENDER_EEVEE", "CYCLES"):
        if fallback in available:
            return fallback
    return available[0] if available else "BLENDER_EEVEE"


def _init_scene(op: dict):
    _clear_scene()
    scene = bpy.context.scene
    scene.render.fps = int(op.get("fps", 24))
    res = op.get("resolution", [1280, 720])
    scene.render.resolution_x = int(res[0])
    scene.render.resolution_y = int(res[1])
    scene.render.resolution_percentage = 100
    scene.frame_start = int(op.get("frame_start", 1))
    scene.frame_end = int(op.get("frame_end", 24))

    engine = _select_available_engine(op.get("preferred_engine", "BLENDER_EEVEE"))
    scene.render.engine = engine

    samples = int(op.get("samples", 16))
    if engine in ("BLENDER_EEVEE", "BLENDER_EEVEE_NEXT") and hasattr(scene, "eevee"):
        if hasattr(scene.eevee, "taa_render_samples"):
            scene.eevee.taa_render_samples = samples
    elif engine == "CYCLES" and hasattr(scene, "cycles"):
        scene.cycles.samples = samples
        scene.cycles.use_denoising = True

    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    if hasattr(scene.view_settings, "view_transform"):
        try:
            scene.view_settings.view_transform = "AgX"
        except Exception:
            pass


def main():
    argv = sys.argv
    if "--" not in argv:
        raise RuntimeError("Expected '-- --operations <path> --config <path>'")
    cli_args = argv[argv.index("--") + 1:]

    parser = argparse.ArgumentParser()
    parser.add_argument("--operations", required=True)
    parser.add_argument("--config", required=True)
    args = parser.parse_args(cli_args)

    with open(args.operations, "r", encoding="utf-8") as f:
        payload = json.load(f)
    with open(args.config, "r", encoding="utf-8") as f:
        config = json.load(f)

    ops = validate_operations_payload(payload)
    assets_runtime.configure(config)
    registry = {"characters": {}, "layers_2d": {}, "work_dir": os.path.dirname(os.path.abspath(args.config))}
    dimension = "mode3d"
    camera_op = None
    init_op = {}
    shot_id = ""

    for op in ops:
        kind = op["op"]
        shot_id = op.get("shot_id", shot_id)
        if kind == "init_scene":
            _init_scene(op)
            init_op = op
            dimension = str(op.get("dimension", "mode3d")).lower()
            registry["profile"] = str(op.get("render_profile", "preview")).lower()
        elif kind == "create_environment":
            create_environment(op, registry)
        elif kind == "create_character":
            create_character(op, registry)
        elif kind == "attach_prop":
            attach_prop(op, registry)
        elif kind == "apply_animation":
            apply_animation(op, registry)
        elif kind == "setup_lighting":
            setup_lighting(op, registry)
        elif kind == "setup_camera":
            camera_op = op
            setup_camera(op, registry)
        elif kind == "create_vfx":
            create_vfx(op, registry)
        elif kind == "apply_facial":
            apply_facial(op, registry)
        elif kind == "create_2d_layer":
            create_2d_layer(op, registry)
        else:
            raise ValueError(f"Unhandled renderer operation: {kind!r}")

    # 2D / hybrid production: resolve cutout hierarchy & keyframes, 2D camera.
    finalize_2d(registry, dimension)
    if dimension == "mode2d":
        setup_2d_camera(camera_op)

    # Physically based render settings (Cycles/Eevee, GPU, denoise, grading).
    scene = bpy.context.scene
    profile = registry.get("profile", "preview")
    info = render_setup.configure(scene, profile, int(init_op.get("samples", 64)),
                                  bool(config.get("cpu_only")), dimension)
    print(f"[sceneforge] render engine={info['engine']} device={info['device']} profile={profile}")
    if dimension != "mode2d":
        render_setup.setup_compositor(scene, profile)

    # Bake simulations (Mantaflow, rigid bodies) deterministically before render.
    bake_simulations(registry)

    # Geometric shot QA (framing / occlusion / ground) for the inspector.
    if dimension != "mode2d":
        try:
            qa_scene.run_qa(registry, config.get("qa_report"), shot_id)
        except Exception as exc:
            print(f"[sceneforge] scene QA failed: {exc}")

    # Save editable .blend project before rendering frames
    blend_output = config.get("blend_output")
    if blend_output:
        os.makedirs(os.path.dirname(blend_output), exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=blend_output)

    frames_dir = config["frames_dir"]
    os.makedirs(frames_dir, exist_ok=True)
    pending_frames = config.get("pending_frames")
    if not pending_frames:
        pending_frames = list(range(bpy.context.scene.frame_start, bpy.context.scene.frame_end + 1))

    import time
    t_start = time.monotonic()
    total = len(pending_frames)
    for i, frame_num in enumerate(pending_frames, 1):
        fnum = int(frame_num)
        t0 = time.monotonic()
        bpy.context.scene.frame_set(fnum)
        bpy.context.scene.render.filepath = os.path.join(frames_dir, f"frame_{fnum:05d}.png")
        bpy.ops.render.render(write_still=True)
        dt = time.monotonic() - t0
        avg = (time.monotonic() - t_start) / i
        print(f"[sceneforge] frame {fnum} ({i}/{total}) {dt:.2f}s  avg {avg:.2f}s  eta {avg * (total - i):.0f}s", flush=True)


if __name__ == "__main__":
    main()
