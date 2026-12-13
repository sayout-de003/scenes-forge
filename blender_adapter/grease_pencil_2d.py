"""2D production executor (Grease Pencil v3, Blender 4.3+ / 5.x) — PRD Section 15.

Replays validated `create_2d_layer` operations produced by the Rust compiler:
  * strokes with outline colour, fill colour and closed/cyclic shapes
  * frame-by-frame replacement drawings (expressions, blinks, lip-sync)
  * bone-like parent hierarchies for cutout / puppet characters
  * transform keyframes (offset, counter-clockwise rotation, scale)

All motion and drawing data is computed deterministically in Rust; nothing
here invents content. 2D space is the XZ plane (x right, z up); `z_depth`
pushes a layer away from the camera (+Y).
"""

import math

import bpy

# Default 2D camera framing (matches sceneforge-assets::cutout2d).
FRAME_WIDTH = 10.0
FRAME_CENTER_Z = 2.8125
GROUND_Z = 0.9


def _material_for(gp_data, cache: dict, stroke: dict):
    color = tuple(float(c) for c in stroke.get("color", (0.0, 0.0, 0.0, 1.0)))
    fill = stroke.get("fill")
    fill = tuple(float(c) for c in fill) if fill else None
    width = float(stroke.get("line_width", 0.02))
    show_stroke = width > 0.002 and color[3] > 0.0
    key = (color, fill, show_stroke)
    if key in cache:
        return cache[key]

    mat = bpy.data.materials.new(name=f"GP2D_{len(bpy.data.materials)}")
    bpy.data.materials.create_gpencil_data(mat)
    gpm = mat.grease_pencil
    gpm.show_stroke = show_stroke
    gpm.color = color
    if fill:
        gpm.show_fill = True
        gpm.fill_color = fill
    else:
        gpm.show_fill = False
    gp_data.materials.append(mat)
    idx = len(gp_data.materials) - 1
    cache[key] = idx
    return idx


def _draw_strokes(drawing, gp_data, mat_cache: dict, strokes: list):
    valid = [s for s in strokes if len(s.get("points", [])) >= 2]
    if not valid:
        return
    base = len(drawing.strokes)
    drawing.add_strokes([len(s["points"]) for s in valid])
    for i, sdef in enumerate(valid):
        stroke = drawing.strokes[base + i]
        stroke.material_index = _material_for(gp_data, mat_cache, sdef)
        stroke.cyclic = bool(sdef.get("cyclic")) or bool(sdef.get("fill"))
        radius = max(0.0005, float(sdef.get("line_width", 0.02)) * 0.5)
        for p_idx, pt in enumerate(sdef["points"]):
            point = stroke.points[p_idx]
            point.position = (float(pt[0]), float(pt[1]), float(pt[2]))
            point.radius = radius


def create_2d_layer(op: dict, registry: dict | None = None):
    """Create one 2D layer as its own Grease Pencil object (parenting is
    resolved later in `finalize_2d`, once every layer exists)."""
    if registry is None:
        registry = {}
    layers = registry.setdefault("layers_2d", {})

    layer_id = op.get("layer_id", "layer_2d")
    frame_start = int(op.get("frame_start", 1))

    gp_data = bpy.data.grease_pencils.new(f"GP_{layer_id}")
    gp_obj = bpy.data.objects.new(f"GP_{layer_id}", gp_data)
    bpy.context.collection.objects.link(gp_obj)
    mat_cache: dict = {}

    strokes = op.get("strokes", [])
    if strokes:
        base_layer = gp_data.layers.new("base")
        base_layer.use_lights = False
        _draw_strokes(base_layer.frames.new(frame_start).drawing, gp_data, mat_cache, strokes)

    frames = sorted(op.get("frames", []), key=lambda f: int(f.get("frame_offset", 0)))
    if frames:
        anim_layer = gp_data.layers.new("frames")
        anim_layer.use_lights = False
        used = set()
        for fdef in frames:
            fnum = frame_start + int(fdef.get("frame_offset", 0))
            if fnum in used:
                continue
            used.add(fnum)
            _draw_strokes(anim_layer.frames.new(fnum).drawing, gp_data, mat_cache, fdef.get("strokes", []))

    layers[layer_id] = {
        "obj": gp_obj,
        "op": op,
    }
    return gp_obj


def finalize_2d(registry: dict, dimension: str):
    """Resolve parent hierarchy, place pivots and bake keyframes."""
    layers = registry.get("layers_2d", {})
    if not layers:
        return

    ground_offset = -GROUND_Z if dimension == "hybrid" else 0.0

    for layer_id, entry in layers.items():
        op = entry["op"]
        obj = entry["obj"]
        pivot = op.get("pivot", [0.0, 0.0])
        depth = float(op.get("z_depth", 0.0))
        parent_id = op.get("parent")
        parent = layers.get(parent_id) if parent_id else None

        if parent is not None:
            obj.parent = parent["obj"]
            parent_depth = float(parent["op"].get("z_depth", 0.0))
            base = (float(pivot[0]), depth - parent_depth, float(pivot[1]))
        else:
            base = (float(pivot[0]), depth, float(pivot[1]) + ground_offset)

        obj.location = base
        entry["base"] = base

    for layer_id, entry in layers.items():
        op = entry["op"]
        obj = entry["obj"]
        base = entry["base"]
        frame_start = int(op.get("frame_start", 1))
        keys = op.get("keyframes", [])
        for k in keys:
            frame = frame_start + int(k.get("frame_offset", 0))
            off = k.get("offset", [0.0, 0.0])
            obj.location = (base[0] + float(off[0]), base[1], base[2] + float(off[1]))
            # IR rotation is counter-clockwise on screen; viewed from -Y that is -Y rotation.
            obj.rotation_euler = (0.0, -math.radians(float(k.get("rotation_deg", 0.0))), 0.0)
            sc = float(k.get("scale", 1.0))
            obj.scale = (sc, sc, sc)
            obj.keyframe_insert(data_path="location", frame=frame)
            obj.keyframe_insert(data_path="rotation_euler", frame=frame)
            obj.keyframe_insert(data_path="scale", frame=frame)
        if not keys:
            obj.location = base


def setup_2d_camera(camera_op: dict | None, sky_color=None):
    """Convert the shot camera into an orthographic 2D camera with 2D moves."""
    scene = bpy.context.scene
    cam_obj = scene.camera
    if cam_obj is None:
        cam_data = bpy.data.cameras.new("Cam2D")
        cam_obj = bpy.data.objects.new("Camera2D", cam_data)
        bpy.context.collection.objects.link(cam_obj)
        scene.camera = cam_obj

    for c in list(cam_obj.constraints):
        cam_obj.constraints.remove(c)
    cam_obj.animation_data_clear()
    cam_obj.parent = None

    cam = cam_obj.data
    cam.animation_data_clear()
    cam.type = "ORTHO"
    cam.clip_start = 0.1
    cam.clip_end = 400.0
    cam.dof.use_dof = False
    cam_obj.rotation_euler = (math.radians(90.0), 0.0, 0.0)

    op = camera_op or {}
    movement = str(op.get("movement", "static")).lower()
    f0 = int(op.get("frame_start", scene.frame_start))
    f1 = max(f0 + 1, int(op.get("frame_end", scene.frame_end)))

    # ortho_scale spans the frame's long side. Landscape: 10 wide x 5.625 tall.
    # Portrait (9:16): 7.2 tall x 4.05 wide, bottom edge kept at ground level.
    portrait = scene.render.resolution_y > scene.render.resolution_x
    base_s = 7.2 if portrait else FRAME_WIDTH
    base_z = 3.6 if portrait else FRAME_CENTER_Z
    pan = 0.6 if portrait else 1.0
    x0 = x1 = 0.0
    z0 = z1 = base_z
    s0 = s1 = base_s
    if "dolly_in" in movement or "zoom_in" in movement or "push" in movement:
        s1 = base_s * 0.8
        z1 = base_z - 0.35
    elif "dolly_out" in movement or "zoom_out" in movement or "pull" in movement:
        s0 = base_s * 0.8
        z0 = base_z - 0.35
    elif "pan_left" in movement:
        x0, x1 = pan, -pan
    elif "pan" in movement or "track" in movement or "orbit" in movement or "follow" in movement:
        x0, x1 = -pan, pan
    elif "crane" in movement or "tilt_up" in movement:
        z0, z1 = base_z - 0.4, base_z + 0.3
    elif "tilt_down" in movement:
        z0, z1 = base_z + 0.3, base_z - 0.4

    cam.sensor_fit = "AUTO"
    for frame, x, z, s in ((f0, x0, z0, s0), (f1, x1, z1, s1)):
        cam_obj.location = (x, -60.0, z)
        cam.ortho_scale = s
        cam_obj.keyframe_insert(data_path="location", frame=frame)
        cam.keyframe_insert(data_path="ortho_scale", frame=frame)

    shake = float(op.get("camera_shake", 0.0))
    if shake > 0.0 or "handheld" in movement:
        amp = 0.02 + 0.08 * min(shake, 1.0)
        for frame in range(f0, f1 + 1, 3):
            t = frame * 0.37
            cam_obj.location = (
                x0 + (x1 - x0) * (frame - f0) / (f1 - f0) + amp * math.sin(t * 2.1),
                -60.0,
                z0 + (z1 - z0) * (frame - f0) / (f1 - f0) + amp * math.cos(t * 1.7),
            )
            cam_obj.keyframe_insert(data_path="location", frame=frame)

    # Flat colours: use the Standard view transform when available.
    try:
        scene.view_settings.view_transform = "Standard"
    except Exception:
        pass
    if sky_color is not None and scene.world is not None:
        scene.world.color = tuple(float(c) for c in sky_color[:3])
