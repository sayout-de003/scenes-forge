"""Rig-independent animation executor.

* Procedural motion library authored on canonical humanoid roles
  (see humanoid.py) with rotations expressed in armature space, so the same
  action plays correctly on the SceneForge stand-in rig and on imported
  Mixamo / Rigify / Unreal / Character Creator / MPFB rigs regardless of bone
  roll conventions.
* Motion-capture / keyframed clips (FBX, GLB, BLEND) retargeted onto the
  character: direct channel remapping when rigs share conventions, otherwise
  world-space constraint retargeting baked to keyframes.
"""

import math

import bpy
from mathutils import Euler

import assets_runtime
import humanoid

D = math.radians


# ---------------------------------------------------------------------------
# Low-level keying
# ---------------------------------------------------------------------------

class Rig:
    def __init__(self, registry: dict, cid: str):
        self.root = registry["characters"].get(cid)
        self.arm = registry.get("rigs", {}).get(cid)
        self.map = registry.get("bone_maps", {}).get(cid, {})

    def bone(self, role: str):
        if self.arm is None:
            return None
        name = self.map.get(role)
        return self.arm.pose.bones.get(name) if name else None

    def key(self, role: str, frame: int, pitch=0.0, yaw=0.0, roll=0.0):
        """Rotate a role about armature-space axes (degrees).

        pitch: +X  (head nods forward / limbs swing backward)
        roll:  +Y  (lean to the character's left)
        yaw:   +Z  (turn to the character's left)
        """
        pb = self.bone(role)
        if pb is None:
            return
        rest = self.arm.data.bones[pb.name].matrix_local.to_3x3()
        r = Euler((D(pitch), D(roll), D(yaw)), "XYZ").to_matrix()
        local = rest.inverted() @ r @ rest
        pb.rotation_mode = "QUATERNION"
        pb.rotation_quaternion = local.to_quaternion()
        pb.keyframe_insert(data_path="rotation_quaternion", frame=frame)

    def key_root(self, frame: int, location=None, yaw_deg=None):
        if self.root is None:
            return
        if location is not None:
            self.root.location = location
            self.root.keyframe_insert(data_path="location", frame=frame)
        if yaw_deg is not None:
            e = self.root.rotation_euler
            self.root.rotation_euler = (e[0], e[1], D(yaw_deg))
            self.root.keyframe_insert(data_path="rotation_euler", frame=frame)


def _frames(f0: int, f1: int, step: int = 2):
    fr = list(range(f0, f1 + 1, max(1, step)))
    if fr[-1] != f1:
        fr.append(f1)
    return fr


def _ease(t: float) -> float:
    t = max(0.0, min(1.0, t))
    return t * t * (3.0 - 2.0 * t)


# ---------------------------------------------------------------------------
# Procedural motion library
# ---------------------------------------------------------------------------

def _idle(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 6):
        ph = (f - f0) / 72.0 * math.tau
        r.key("chest", f, pitch=-1.5 * k * math.sin(ph))
        r.key("head", f, pitch=1.0 * k * math.sin(ph + 0.6), yaw=2.0 * k * math.sin(ph * 0.5))
        r.key("upper_arm_L", f, roll=-6.0, pitch=1.5 * math.sin(ph))
        r.key("upper_arm_R", f, roll=6.0, pitch=1.5 * math.sin(ph))
        r.key("forearm_L", f, pitch=-8.0)
        r.key("forearm_R", f, pitch=-8.0)


def _locomotion(r: Rig, f0, f1, k, run: bool):
    period = 16.0 if run else 26.0
    swing = (38.0 if run else 24.0) * k
    for f in _frames(f0, f1, 2):
        ph = (f - f0) / period * math.tau
        s = math.sin(ph)
        r.key("thigh_L", f, pitch=-swing * s)
        r.key("thigh_R", f, pitch=swing * s)
        r.key("shin_L", f, pitch=max(0.0, swing * 1.4 * math.sin(ph + 1.2)))
        r.key("shin_R", f, pitch=max(0.0, swing * 1.4 * math.sin(ph + math.pi + 1.2)))
        r.key("foot_L", f, pitch=-0.3 * swing * math.sin(ph + 0.5))
        r.key("foot_R", f, pitch=0.3 * swing * math.sin(ph + 0.5))
        r.key("upper_arm_L", f, pitch=0.75 * swing * s, roll=-8.0)
        r.key("upper_arm_R", f, pitch=-0.75 * swing * s, roll=8.0)
        r.key("forearm_L", f, pitch=-(25.0 if run else 12.0))
        r.key("forearm_R", f, pitch=-(25.0 if run else 12.0))
        r.key("chest", f, yaw=-5.0 * k * s, pitch=(8.0 if run else 2.0))
        r.key("hips", f, yaw=6.0 * k * s)


def _look_up(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / max(1, (f1 - f0) * 0.6))
        r.key("chest", f, pitch=-8.0 * k * t)
        r.key("neck", f, pitch=-12.0 * k * t)
        r.key("head", f, pitch=-22.0 * k * t, yaw=4.0 * t)
        r.key("upper_arm_L", f, roll=-6.0)
        r.key("upper_arm_R", f, roll=6.0)


def _raise_arms(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / max(1, (f1 - f0) * 0.5))
        r.key("upper_arm_L", f, pitch=-70.0 * k * t, roll=-25.0 * t)
        r.key("upper_arm_R", f, pitch=-70.0 * k * t, roll=25.0 * t)
        r.key("forearm_L", f, pitch=-30.0 * t)
        r.key("forearm_R", f, pitch=-30.0 * t)
        r.key("head", f, pitch=-18.0 * t)
        r.key("chest", f, pitch=-6.0 * t)


def _flute(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 4):
        ph = (f - f0) / 48.0 * math.tau
        r.key("upper_arm_L", f, pitch=-55.0, roll=20.0, yaw=30.0)
        r.key("forearm_L", f, pitch=-95.0, yaw=25.0)
        r.key("upper_arm_R", f, pitch=-50.0, roll=-25.0, yaw=-20.0)
        r.key("forearm_R", f, pitch=-100.0, yaw=-30.0)
        r.key("head", f, roll=-8.0 + 3.0 * math.sin(ph), pitch=4.0, yaw=-6.0)
        r.key("chest", f, roll=2.5 * k * math.sin(ph), yaw=-3.0 * math.sin(ph * 0.5))
        r.key("hips", f, roll=-1.5 * math.sin(ph))


def _turn(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / max(1, (f1 - f0) * 0.4))
        r.key("hips", f, yaw=20.0 * k * t)
        r.key("chest", f, yaw=25.0 * k * t)
        r.key("head", f, yaw=35.0 * k * t, pitch=-4.0 * t)
        r.key("upper_arm_L", f, roll=-10.0, pitch=-10.0 * t)
        r.key("upper_arm_R", f, roll=10.0, pitch=-20.0 * t)


def _wave(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 2):
        t = _ease((f - f0) / 10.0)
        osc = math.sin((f - f0) / 8.0 * math.tau)
        r.key("upper_arm_R", f, roll=150.0 * t, pitch=-15.0 * t)
        r.key("forearm_R", f, roll=25.0 * t * osc, pitch=-20.0 * t)
        r.key("upper_arm_L", f, roll=-6.0)
        r.key("head", f, roll=4.0 * t)


def _jump(r: Rig, f0, f1, k, base):
    n = max(2, f1 - f0)
    for f in _frames(f0, f1, 2):
        u = (f - f0) / n
        crouch = math.exp(-((u - 0.2) ** 2) / 0.004) + math.exp(-((u - 0.85) ** 2) / 0.004)
        air = max(0.0, math.sin(min(1.0, max(0.0, (u - 0.25) / 0.55)) * math.pi))
        r.key("thigh_L", f, pitch=-45.0 * crouch - 25.0 * air)
        r.key("thigh_R", f, pitch=-45.0 * crouch - 20.0 * air)
        r.key("shin_L", f, pitch=80.0 * crouch + 40.0 * air)
        r.key("shin_R", f, pitch=80.0 * crouch + 45.0 * air)
        r.key("upper_arm_L", f, pitch=40.0 * crouch - 120.0 * air)
        r.key("upper_arm_R", f, pitch=40.0 * crouch - 120.0 * air)
        r.key("chest", f, pitch=20.0 * crouch)
        if base is not None:
            r.key_root(f, location=(base[0], base[1], base[2] + 0.8 * k * air - 0.15 * crouch))


def _sit(r: Rig, f0, f1, k, base):
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / max(1, (f1 - f0) * 0.4))
        r.key("thigh_L", f, pitch=-85.0 * t)
        r.key("thigh_R", f, pitch=-85.0 * t)
        r.key("shin_L", f, pitch=85.0 * t)
        r.key("shin_R", f, pitch=85.0 * t)
        r.key("chest", f, pitch=6.0 * t)
        if base is not None:
            r.key_root(f, location=(base[0], base[1], base[2] - 0.42 * t))


def _dance(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 2):
        ph = (f - f0) / 20.0 * math.tau
        r.key("hips", f, roll=8.0 * k * math.sin(ph), yaw=10.0 * math.sin(ph * 0.5))
        r.key("chest", f, roll=-6.0 * math.sin(ph), yaw=-12.0 * math.sin(ph * 0.5))
        r.key("upper_arm_L", f, roll=-60.0 - 30.0 * math.sin(ph), pitch=-30.0 * math.cos(ph))
        r.key("upper_arm_R", f, roll=60.0 - 30.0 * math.sin(ph), pitch=30.0 * math.cos(ph))
        r.key("forearm_L", f, pitch=-60.0)
        r.key("forearm_R", f, pitch=-60.0)
        r.key("thigh_L", f, pitch=-15.0 * max(0.0, math.sin(ph)))
        r.key("thigh_R", f, pitch=-15.0 * max(0.0, -math.sin(ph)))
        r.key("head", f, roll=6.0 * math.sin(ph + 0.5))


def _strike(r: Rig, f0, f1, k, kick: bool):
    for f in _frames(f0, f1, 1):
        u = (f - f0) / max(1, f1 - f0)
        hit = max(0.0, math.sin(min(1.0, u * 2.0) * math.pi))
        r.key("hips", f, yaw=-15.0 * hit)
        r.key("chest", f, yaw=-25.0 * hit)
        if kick:
            r.key("thigh_R", f, pitch=-85.0 * hit)
            r.key("shin_R", f, pitch=60.0 * (1.0 - hit))
            r.key("upper_arm_L", f, pitch=-30.0, roll=-30.0)
            r.key("upper_arm_R", f, pitch=20.0, roll=30.0)
        else:
            r.key("upper_arm_R", f, pitch=-85.0 * hit, roll=10.0)
            r.key("forearm_R", f, pitch=-90.0 * (1.0 - hit))
            r.key("upper_arm_L", f, pitch=-60.0, roll=-20.0)
            r.key("forearm_L", f, pitch=-110.0)


def _guard(r: Rig, f0, f1, k, dodge: bool, base):
    for f in _frames(f0, f1, 2):
        u = (f - f0) / max(1, f1 - f0)
        t = _ease(u * 3.0)
        r.key("upper_arm_L", f, pitch=-60.0 * t, roll=-15.0)
        r.key("upper_arm_R", f, pitch=-60.0 * t, roll=15.0)
        r.key("forearm_L", f, pitch=-120.0 * t)
        r.key("forearm_R", f, pitch=-120.0 * t)
        r.key("chest", f, pitch=10.0 * t, roll=(15.0 * math.sin(u * math.pi) if dodge else 0.0))
        if dodge and base is not None:
            r.key_root(f, location=(base[0] + 0.5 * math.sin(u * math.pi), base[1], base[2]))


def _pick_up(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 2):
        u = (f - f0) / max(1, f1 - f0)
        bend = math.sin(min(1.0, u * 1.6) * math.pi * 0.5) * (1.0 if u < 0.6 else max(0.0, 1.0 - (u - 0.6) / 0.4))
        r.key("chest", f, pitch=45.0 * bend)
        r.key("spine", f, pitch=20.0 * bend)
        r.key("thigh_L", f, pitch=-35.0 * bend)
        r.key("thigh_R", f, pitch=-35.0 * bend)
        r.key("shin_L", f, pitch=55.0 * bend)
        r.key("shin_R", f, pitch=55.0 * bend)
        r.key("upper_arm_R", f, pitch=-50.0 * bend)
        r.key("upper_arm_L", f, pitch=-30.0 * bend)


def _emotion(r: Rig, f0, f1, k, emotion: str):
    poses = {
        "surprise": dict(chest=(-10, 0, 0), head=(-12, 0, 0), ual=(-40, -30, 0), uar=(-40, 30, 0), fl=-70),
        "fear": dict(chest=(18, 0, 0), head=(10, 0, 0), ual=(-50, -10, 0), uar=(-50, 10, 0), fl=-120),
        "anger": dict(chest=(8, 0, 0), head=(6, 0, 0), ual=(-10, -18, 0), uar=(-10, 18, 0), fl=-60),
        "happiness": dict(chest=(-6, 0, 0), head=(-8, 4, 0), ual=(-20, -40, 0), uar=(-20, 40, 0), fl=-40),
        "sad": dict(chest=(15, 0, 0), head=(22, 0, 0), ual=(0, -4, 0), uar=(0, 4, 0), fl=-5),
    }
    p = poses.get(emotion, poses["happiness"])
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / 12.0)
        sway = math.sin((f - f0) / 40.0 * math.tau) * 1.5
        r.key("chest", f, pitch=p["chest"][0] * t * k, roll=sway)
        r.key("head", f, pitch=p["head"][0] * t * k, roll=p["head"][1] * t)
        r.key("upper_arm_L", f, pitch=p["ual"][0] * t, roll=p["ual"][1] * t)
        r.key("upper_arm_R", f, pitch=p["uar"][0] * t, roll=p["uar"][1] * t)
        r.key("forearm_L", f, pitch=p["fl"] * t)
        r.key("forearm_R", f, pitch=p["fl"] * t)


def _talk(r: Rig, f0, f1, k):
    for f in _frames(f0, f1, 4):
        ph = (f - f0) / 30.0 * math.tau
        r.key("head", f, pitch=3.0 * math.sin(ph * 1.3), yaw=4.0 * math.sin(ph * 0.7))
        r.key("upper_arm_R", f, pitch=-25.0 - 10.0 * math.sin(ph), roll=12.0)
        r.key("forearm_R", f, pitch=-70.0 - 15.0 * math.sin(ph + 0.8))
        r.key("upper_arm_L", f, roll=-6.0)
        r.key("chest", f, yaw=3.0 * math.sin(ph * 0.5))


def _emerge(r: Rig, f0, f1, k, start, end):
    for f in _frames(f0, f1, 3):
        t = _ease((f - f0) / max(1, f1 - f0))
        r.key("chest", f, pitch=25.0 * (1.0 - t) - 5.0 * t)
        r.key("spine", f, pitch=15.0 * (1.0 - t))
        r.key("head", f, pitch=20.0 * (1.0 - t) - 10.0 * t)
        r.key("upper_arm_L", f, pitch=-50.0 * t, roll=-25.0 * t)
        r.key("upper_arm_R", f, pitch=-50.0 * t, roll=25.0 * t)


ACTIONS = {
    "walk": lambda r, f0, f1, k, ctx: _locomotion(r, f0, f1, k, False),
    "run": lambda r, f0, f1, k, ctx: _locomotion(r, f0, f1, k, True),
    "jump": lambda r, f0, f1, k, ctx: _jump(r, f0, f1, k, ctx["base"]),
    "look_up": lambda r, f0, f1, k, ctx: _look_up(r, f0, f1, k),
    "sky": lambda r, f0, f1, k, ctx: _look_up(r, f0, f1, k),
    "raise_arms": lambda r, f0, f1, k, ctx: _raise_arms(r, f0, f1, k),
    "wonder": lambda r, f0, f1, k, ctx: _raise_arms(r, f0, f1, k),
    "flute": lambda r, f0, f1, k, ctx: _flute(r, f0, f1, k),
    "turn": lambda r, f0, f1, k, ctx: _turn(r, f0, f1, k),
    "wave": lambda r, f0, f1, k, ctx: _wave(r, f0, f1, k),
    "sit": lambda r, f0, f1, k, ctx: _sit(r, f0, f1, k, ctx["base"]),
    "dance": lambda r, f0, f1, k, ctx: _dance(r, f0, f1, k),
    "punch": lambda r, f0, f1, k, ctx: _strike(r, f0, f1, k, False),
    "attack": lambda r, f0, f1, k, ctx: _strike(r, f0, f1, k, False),
    "kick": lambda r, f0, f1, k, ctx: _strike(r, f0, f1, k, True),
    "block": lambda r, f0, f1, k, ctx: _guard(r, f0, f1, k, False, ctx["base"]),
    "dodge": lambda r, f0, f1, k, ctx: _guard(r, f0, f1, k, True, ctx["base"]),
    "pick_up": lambda r, f0, f1, k, ctx: _pick_up(r, f0, f1, k),
    "hold": lambda r, f0, f1, k, ctx: _pick_up(r, f0, f1, k),
    "release": lambda r, f0, f1, k, ctx: _pick_up(r, f0, f1, k),
    "talk": lambda r, f0, f1, k, ctx: _talk(r, f0, f1, k),
    "speak": lambda r, f0, f1, k, ctx: _talk(r, f0, f1, k),
    "emerge": lambda r, f0, f1, k, ctx: _emerge(r, f0, f1, k, ctx["start"], ctx["end"]),
    "surprise": lambda r, f0, f1, k, ctx: _emotion(r, f0, f1, k, "surprise"),
    "fear": lambda r, f0, f1, k, ctx: _emotion(r, f0, f1, k, "fear"),
    "anger": lambda r, f0, f1, k, ctx: _emotion(r, f0, f1, k, "anger"),
    "happ": lambda r, f0, f1, k, ctx: _emotion(r, f0, f1, k, "happiness"),
    "sad": lambda r, f0, f1, k, ctx: _emotion(r, f0, f1, k, "sad"),
}


# ---------------------------------------------------------------------------
# Motion clip retargeting
# ---------------------------------------------------------------------------

def _retarget_clip(r: Rig, op: dict, cid: str, f0: int, f1: int):
    clip = op["motion"]
    path = assets_runtime.resolve(clip["asset_id"], clip.get("entry"))
    coll, objs = assets_runtime.import_model(path, f"MOCAP_{cid}_{f0}")
    src_arm = next((o for o in objs if o.type == "ARMATURE"), None)
    actions = [a for a in bpy.data.actions if a.users >= 0]
    action = None
    if clip.get("action_name"):
        action = bpy.data.actions.get(clip["action_name"])
    if action is None and src_arm is not None and src_arm.animation_data:
        action = src_arm.animation_data.action
    if action is None and actions:
        action = actions[-1]
    if src_arm is None or action is None or r.arm is None:
        raise RuntimeError(f"motion clip {clip['asset_id']} has no armature/action to retarget")

    speed = max(0.05, float(clip.get("speed", 1.0)))
    src_map = humanoid.resolve_bone_map(src_arm)
    same_rig = set(src_arm.data.bones.keys()) <= set(r.arm.data.bones.keys())

    if same_rig:
        # Identical conventions: play the action through the NLA on the target.
        r.arm.animation_data_create()
        track = r.arm.animation_data.nla_tracks.new()
        strip = track.strips.new(action.name, int(f0), action)
        strip.scale = 1.0 / speed
        strip.extrapolation = "HOLD" if not op.get("loop_motion") else "HOLD_FORWARD"
        if op.get("loop_motion"):
            span = (strip.frame_end - strip.frame_start) or 1
            strip.repeat = max(1.0, (f1 - f0 + 1) / span)
    else:
        # Different rigs: world-space rotation constraints, then bake.
        src_arm.animation_data_create()
        src_arm.animation_data.action = action
        src_arm.location = r.root.location if r.root is not None else (0, 0, 0)
        cons = []
        for role, tgt_name in r.map.items():
            src_name = src_map.get(role)
            if not src_name:
                continue
            pb = r.arm.pose.bones.get(tgt_name)
            c = pb.constraints.new("COPY_ROTATION")
            c.target = src_arm
            c.subtarget = src_name
            c.mix_mode = "REPLACE"
            c.target_space = "WORLD"
            c.owner_space = "WORLD"
            cons.append((pb, c))
        bpy.context.scene.frame_set(f0)
        for o in bpy.context.selected_objects:
            o.select_set(False)
        r.arm.select_set(True)
        bpy.context.view_layer.objects.active = r.arm
        try:
            with bpy.context.temp_override(active_object=r.arm, object=r.arm, selected_objects=[r.arm]):
                bpy.ops.object.mode_set(mode="POSE")
                bpy.ops.pose.select_all(action="SELECT")
                bpy.ops.nla.bake(
                    frame_start=int(f0), frame_end=int(f1), only_selected=True,
                    visual_keying=True, clear_constraints=True, bake_types={"POSE"},
                )
                bpy.ops.object.mode_set(mode="OBJECT")
        except Exception as exc:
            for pb, c in cons:
                if c.name in pb.constraints:
                    pb.constraints.remove(c)
            raise RuntimeError(f"retarget bake failed for {cid}: {exc}")

    # Hide the source rig/meshes from render.
    layer_coll = bpy.context.view_layer.layer_collection.children.get(coll.name)
    if layer_coll is not None:
        layer_coll.exclude = True


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------

def apply_animation(op: dict, registry: dict):
    cid = op["character_id"]
    r = Rig(registry, cid)
    if r.root is None:
        return

    action = op["action"].lower()
    f0 = int(op["frame_start"])
    f1 = max(f0 + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))

    start = op.get("start_position")
    end = op.get("end_position")
    if start is not None:
        r.key_root(f0, location=tuple(start))
    if end is not None:
        r.key_root(f1, location=tuple(end))
    if op.get("facing_deg") is not None:
        r.key_root(f0, yaw_deg=float(op["facing_deg"]))

    if op.get("motion"):
        _retarget_clip(r, op, cid, f0, f1)
        return

    base = tuple(start) if start is not None else tuple(r.root.location)
    ctx = {"base": base, "start": start, "end": end}
    for key, fn in ACTIONS.items():
        if key in action:
            fn(r, f0, f1, k, ctx)
            return
    _idle(r, f0, f1, k)
