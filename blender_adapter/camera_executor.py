"""Cinematography camera builder & keyframed motion executor."""

import math
import bpy
from mathutils import Vector


def _default_position_for_type(camera_type: str) -> tuple[float, float, float]:
    ct = camera_type.lower()
    if "extreme_wide" in ct:
        return (0.0, -11.0, 3.2)
    if "wide" in ct:
        return (0.5, -7.5, 2.2)
    if "close_up" in ct:
        return (0.4, -2.3, 1.55)
    if "over_the_shoulder" in ct:
        return (-1.6, -4.8, 1.65)
    return (0.0, -4.5, 1.6)


def setup_camera(op: dict, registry: dict):
    shot_id = op["shot_id"]
    ctype = op.get("camera_type", "medium")
    movement = op.get("movement", "slow_dolly_in").lower()
    f0 = int(op.get("frame_start", 1))
    f1 = max(f0 + 1, int(op.get("frame_end", 24)))

    pos = tuple(op["position"]) if op.get("position") else _default_position_for_type(ctype)
    target_pt = tuple(op["target"]) if op.get("target") else (0.0, 0.0, 1.35)

    # Create target empty so Track-To constraint guarantees sharp framing across movement
    target_empty = bpy.data.objects.new(f"CamTarget_{shot_id}", None)
    bpy.context.collection.objects.link(target_empty)
    target_empty.location = target_pt

    cam_data = bpy.data.cameras.new(f"Cam_{shot_id}")
    cam_data.lens = float(op.get("focal_length_mm", 35.0))
    cam_data.clip_start = 0.1
    cam_data.clip_end = 250.0

    if op.get("depth_of_field", False):
        cam_data.dof.use_dof = True
        cam_data.dof.aperture_fstop = float(op.get("aperture_fstop", 2.8))
        focus_cid = op.get("focus_target")
        if focus_cid and focus_cid in registry["characters"]:
            cam_data.dof.focus_object = registry["characters"][focus_cid]
        else:
            cam_data.dof.focus_distance = (Vector(pos) - Vector(target_pt)).length

    cam_obj = bpy.data.objects.new(f"Camera_{shot_id}", cam_data)
    bpy.context.collection.objects.link(cam_obj)
    cam_obj.location = pos

    track = cam_obj.constraints.new(type="TRACK_TO")
    track.target = target_empty
    track.track_axis = "TRACK_NEGATIVE_Z"
    track.up_axis = "UP_Y"

    bpy.context.scene.camera = cam_obj

    # Animate camera motion
    cam_obj.location = pos
    cam_obj.keyframe_insert(data_path="location", frame=f0)

    v_pos = Vector(pos)
    v_tgt = Vector(target_pt)
    direction = (v_tgt - v_pos).normalized()

    if "dolly_in" in movement:
        end_pos = v_pos + direction * min(1.8, (v_tgt - v_pos).length * 0.35)
    elif "dolly_out" in movement:
        end_pos = v_pos - direction * 1.6
    elif "orbit" in movement:
        offset = v_pos - v_tgt
        angle = math.radians(24.0)
        rx = offset.x * math.cos(angle) - offset.y * math.sin(angle)
        ry = offset.x * math.sin(angle) + offset.y * math.cos(angle)
        end_pos = v_tgt + Vector((rx, ry, offset.z + 0.12))
    elif "crane_up" in movement:
        end_pos = v_pos + Vector((0.35, 0.4, 1.35))
        target_empty.location = v_tgt
        target_empty.keyframe_insert(data_path="location", frame=f0)
        target_empty.location = v_tgt + Vector((0.0, 0.0, 0.65))
        target_empty.keyframe_insert(data_path="location", frame=f1)
    elif "pan" in movement:
        end_pos = v_pos + Vector((1.2, 0.0, 0.0))
    elif "tilt" in movement:
        end_pos = v_pos
        target_empty.location = v_tgt
        target_empty.keyframe_insert(data_path="location", frame=f0)
        target_empty.location = v_tgt + Vector((0.0, 0.0, 1.2))
        target_empty.keyframe_insert(data_path="location", frame=f1)
    else:
        end_pos = v_pos

    cam_obj.location = tuple(end_pos)
    cam_obj.keyframe_insert(data_path="location", frame=f1)
    return cam_obj
