"""Deterministic bone & facial expression animation executor."""

import math
import bpy


def _key_bone(arm, bone_name: str, frame: int, loc=None, rot_euler=None):
    pb = arm.pose.bones.get(bone_name)
    if pb is None:
        return
    pb.rotation_mode = "XYZ"
    if loc is not None:
        pb.location = loc
        pb.keyframe_insert(data_path="location", frame=frame)
    if rot_euler is not None:
        pb.rotation_euler = rot_euler
        pb.keyframe_insert(data_path="rotation_euler", frame=frame)


def _apply_expression(arm, expression: str, frame_start: int, frame_end: int):
    if not expression:
        return
    expr = expression.lower()
    if "wonder" in expr or "awe" in expr or "surprise" in expr:
        _key_bone(arm, "brow_L", frame_start, loc=(0, 0, 0.0), rot_euler=(0, 0, 0.0))
        _key_bone(arm, "brow_L", frame_end, loc=(0, 0, 0.025), rot_euler=(0, -0.22, 0))
        _key_bone(arm, "brow_R", frame_start, loc=(0, 0, 0.0), rot_euler=(0, 0, 0.0))
        _key_bone(arm, "brow_R", frame_end, loc=(0, 0, 0.025), rot_euler=(0, 0.22, 0))
    elif "determined" in expr or "anger" in expr:
        _key_bone(arm, "brow_L", frame_start, loc=(0, 0, -0.012), rot_euler=(0, 0.18, 0))
        _key_bone(arm, "brow_R", frame_start, loc=(0, 0, -0.012), rot_euler=(0, -0.18, 0))
    else:
        _key_bone(arm, "brow_L", frame_start, loc=(0, 0, 0.008), rot_euler=(0, -0.06, 0))
        _key_bone(arm, "brow_R", frame_start, loc=(0, 0, 0.008), rot_euler=(0, 0.06, 0))


def apply_animation(op: dict, registry: dict):
    cid = op["character_id"]
    arm = registry["characters"].get(cid)
    if arm is None:
        return

    action = op["action"].lower()
    f0 = int(op["frame_start"])
    f1 = max(f0 + 1, int(op["frame_end"]))
    mid = (f0 + f1) // 2
    intensity = float(op.get("intensity", 1.0))

    # Root object translation / facing across shot
    start_pos = op.get("start_position")
    end_pos = op.get("end_position")
    if start_pos is not None:
        arm.location = tuple(start_pos)
        arm.keyframe_insert(data_path="location", frame=f0)
    if end_pos is not None:
        arm.location = tuple(end_pos)
        arm.keyframe_insert(data_path="location", frame=f1)
    if op.get("facing_deg") is not None:
        arm.rotation_euler = (0.0, 0.0, math.radians(float(op["facing_deg"])))
        arm.keyframe_insert(data_path="rotation_euler", frame=f0)

    _apply_expression(arm, op.get("expression"), f0, f1)

    if "look_up" in action or "sky" in action:
        _key_bone(arm, "spine", f0, rot_euler=(0.0, 0.0, 0.0))
        _key_bone(arm, "spine", f1, rot_euler=(-0.14 * intensity, 0.0, 0.0))
        _key_bone(arm, "head", f0, rot_euler=(0.0, 0.0, 0.0))
        _key_bone(arm, "head", f1, rot_euler=(-0.48 * intensity, 0.0, 0.08))
    elif "raise_arms" in action or "wonder" in action:
        _key_bone(arm, "head", f0, rot_euler=(-0.25, 0, 0))
        _key_bone(arm, "head", f1, rot_euler=(-0.45, 0, -0.08))
        _key_bone(arm, "arm_L", f0, rot_euler=(0.0, 0.0, 0.0))
        _key_bone(arm, "arm_L", f1, rot_euler=(0.65 * intensity, 0.25, 0.0))
        _key_bone(arm, "arm_R", f0, rot_euler=(0.0, 0.0, 0.0))
        _key_bone(arm, "arm_R", f1, rot_euler=(0.65 * intensity, -0.25, 0.0))
        _key_bone(arm, "forearm_L", f1, rot_euler=(0.55, 0.0, 0.0))
        _key_bone(arm, "forearm_R", f1, rot_euler=(0.55, 0.0, 0.0))
    elif "flute" in action:
        _key_bone(arm, "arm_L", f0, rot_euler=(0.75, 0.35, 0.0))
        _key_bone(arm, "forearm_L", f0, rot_euler=(0.85, 0.0, 0.45))
        _key_bone(arm, "arm_R", f0, rot_euler=(0.75, -0.35, 0.0))
        _key_bone(arm, "forearm_R", f0, rot_euler=(0.85, 0.0, -0.45))
        _key_bone(arm, "head", f0, rot_euler=(0.08, 0.0, -0.14))
        _key_bone(arm, "head", mid, rot_euler=(0.12, 0.0, 0.14))
        _key_bone(arm, "head", f1, rot_euler=(0.08, 0.0, -0.10))
        _key_bone(arm, "spine", f0, rot_euler=(0.0, 0.0, -0.05))
        _key_bone(arm, "spine", mid, rot_euler=(0.03, 0.0, 0.05))
        _key_bone(arm, "spine", f1, rot_euler=(0.0, 0.0, -0.04))
    elif "emerge" in action or "colossus" in action:
        _key_bone(arm, "spine", f0, rot_euler=(0.25, 0, 0))
        _key_bone(arm, "spine", f1, rot_euler=(-0.06, 0, 0))
        _key_bone(arm, "arm_L", f0, rot_euler=(0.1, 0, 0))
        _key_bone(arm, "arm_L", f1, rot_euler=(0.55, 0.25, 0))
        _key_bone(arm, "arm_R", f0, rot_euler=(0.1, 0, 0))
        _key_bone(arm, "arm_R", f1, rot_euler=(0.55, -0.25, 0))
        _key_bone(arm, "head", f0, rot_euler=(0.2, 0, 0))
        _key_bone(arm, "head", f1, rot_euler=(-0.1, 0, 0))
    elif "turn" in action:
        _key_bone(arm, "spine", f0, rot_euler=(0, 0, 0))
        _key_bone(arm, "spine", f1, rot_euler=(0, 0, 0.45))
        _key_bone(arm, "head", f0, rot_euler=(0, 0, 0))
        _key_bone(arm, "head", f1, rot_euler=(-0.05, 0, 0.65))
    elif "walk" in action or "run" in action:
        step = 0.55 if "run" in action else 0.35
        steps = max(2, (f1 - f0) // 8)
        for i in range(steps + 1):
            fr = f0 + int((f1 - f0) * (i / steps))
            sign = 1.0 if i % 2 == 0 else -1.0
            _key_bone(arm, "leg_L", fr, rot_euler=(step * sign, 0, 0))
            _key_bone(arm, "leg_R", fr, rot_euler=(-step * sign, 0, 0))
            _key_bone(arm, "arm_L", fr, rot_euler=(-step * 0.7 * sign, 0, 0))
            _key_bone(arm, "arm_R", fr, rot_euler=(step * 0.7 * sign, 0, 0))
    else:
        # Subtle stand_idle breathing
        _key_bone(arm, "spine", f0, rot_euler=(0.0, 0.0, 0.0))
        _key_bone(arm, "spine", mid, rot_euler=(-0.04, 0.0, 0.0))
        _key_bone(arm, "spine", f1, rot_euler=(0.0, 0.0, 0.0))
