"""Facial performance: expressions, blinks and lip-sync visemes.

Drives, in order of preference:
  1. Shape keys on imported characters: ARKit 52 blendshapes (Character
     Creator, MetaHuman/Live Link exports, Ready Player Me, Faceit...) and
     Oculus visemes (viseme_aa, viseme_PP, ...).
  2. A jaw bone (any rig with a mapped `jaw` role).
  3. The SceneForge stand-in rig (brow bones + mouth object).

Mouth cues are Rhubarb Lip Sync shapes A-H/X converted to frames by the
Rust compiler; nothing here guesses timing.
"""

import math
import random

import bpy
from mathutils import Euler

# Rhubarb shape -> (oculus viseme, ARKit weights, jaw openness 0..1)
VISEMES = {
    "A": ("viseme_PP", {"mouthClose": 0.6, "mouthPressLeft": 0.5, "mouthPressRight": 0.5}, 0.0),
    "B": ("viseme_kk", {"jawOpen": 0.15, "mouthStretchLeft": 0.3, "mouthStretchRight": 0.3}, 0.15),
    "C": ("viseme_E", {"jawOpen": 0.35, "mouthStretchLeft": 0.2, "mouthStretchRight": 0.2}, 0.35),
    "D": ("viseme_aa", {"jawOpen": 0.7, "mouthLowerDownLeft": 0.3, "mouthLowerDownRight": 0.3}, 0.7),
    "E": ("viseme_O", {"jawOpen": 0.35, "mouthFunnel": 0.55}, 0.35),
    "F": ("viseme_U", {"jawOpen": 0.1, "mouthPucker": 0.8}, 0.1),
    "G": ("viseme_FF", {"mouthRollLower": 0.55, "mouthUpperUpLeft": 0.3, "mouthUpperUpRight": 0.3}, 0.05),
    "H": ("viseme_nn", {"jawOpen": 0.3}, 0.3),
    "X": ("viseme_sil", {}, 0.0),
}

EXPRESSIONS = {
    "happy": {"mouthSmileLeft": 0.7, "mouthSmileRight": 0.7, "cheekSquintLeft": 0.4, "cheekSquintRight": 0.4},
    "joy": {"mouthSmileLeft": 0.9, "mouthSmileRight": 0.9, "cheekSquintLeft": 0.6, "cheekSquintRight": 0.6, "jawOpen": 0.15},
    "serene": {"mouthSmileLeft": 0.25, "mouthSmileRight": 0.25, "eyeSquintLeft": 0.15, "eyeSquintRight": 0.15},
    "sad": {"mouthFrownLeft": 0.6, "mouthFrownRight": 0.6, "browInnerUp": 0.7},
    "anger": {"browDownLeft": 0.8, "browDownRight": 0.8, "noseSneerLeft": 0.4, "noseSneerRight": 0.4, "mouthPressLeft": 0.4, "mouthPressRight": 0.4},
    "angry": {"browDownLeft": 0.8, "browDownRight": 0.8, "noseSneerLeft": 0.4, "noseSneerRight": 0.4},
    "determined": {"browDownLeft": 0.45, "browDownRight": 0.45, "mouthPressLeft": 0.3, "mouthPressRight": 0.3},
    "fear": {"browInnerUp": 0.8, "eyeWideLeft": 0.7, "eyeWideRight": 0.7, "mouthStretchLeft": 0.4, "mouthStretchRight": 0.4},
    "surprise": {"browInnerUp": 0.8, "browOuterUpLeft": 0.7, "browOuterUpRight": 0.7, "eyeWideLeft": 0.6, "eyeWideRight": 0.6, "jawOpen": 0.35},
    "wonder": {"browInnerUp": 0.5, "browOuterUpLeft": 0.4, "browOuterUpRight": 0.4, "eyeWideLeft": 0.35, "eyeWideRight": 0.35, "jawOpen": 0.12},
    "awe": {"browInnerUp": 0.6, "browOuterUpLeft": 0.5, "browOuterUpRight": 0.5, "eyeWideLeft": 0.4, "eyeWideRight": 0.4, "jawOpen": 0.2},
    "awakened": {"eyeWideLeft": 0.8, "eyeWideRight": 0.8, "browDownLeft": 0.3, "browDownRight": 0.3},
    "neutral": {},
}

def _expression_weights(expr: str) -> dict:
    e = (expr or "").lower()
    for key, w in EXPRESSIONS.items():
        if key in e:
            return w
    return {}


class ShapeKeyFace:
    def __init__(self, meshes):
        self.blocks = {}
        for m in meshes:
            for kb in m.data.shape_keys.key_blocks[1:]:
                norm = kb.name.lower().replace("_", "").replace(".", "").replace(" ", "")
                self.blocks.setdefault(norm, []).append(kb)

    def find(self, name: str):
        n = name.lower().replace("_", "")
        if n in self.blocks:
            return self.blocks[n]
        # tolerate prefixes like "Face_" / "A01_" / "CC_"
        for k, v in self.blocks.items():
            if k.endswith(n):
                return v
        return []

    def has_any(self) -> bool:
        return any(self.find(k) for k in ("jawOpen", "eyeBlinkLeft", "viseme_aa", "mouthSmileLeft"))

    def key(self, frame: int, weights: dict, channels):
        for ch in channels:
            for kb in self.find(ch):
                kb.value = float(weights.get(ch, 0.0))
                kb.keyframe_insert(data_path="value", frame=frame)


def _blink_frames(seed: int, f0: int, f1: int, fps: int):
    rng = random.Random(seed)
    t = f0 + int(rng.uniform(0.8, 2.5) * fps)
    out = []
    while t + 5 < f1:
        out.append(t)
        t += int(rng.uniform(2.0, 5.0) * fps)
    return out


def apply_facial(op: dict, registry: dict):
    cid = op["character_id"]
    f0 = int(op.get("frame_start", 1))
    f1 = max(f0 + 1, int(op.get("frame_end", f0 + 24)))
    fps = bpy.context.scene.render.fps
    expressions = sorted(op.get("expressions") or [], key=lambda e: e[0])
    cues = op.get("mouth_cues") or []
    blinks = _blink_frames(int(op.get("blink_seed", 7)), f0, f1, fps)

    meshes = registry.get("face_meshes", {}).get(cid) or []
    face = ShapeKeyFace(meshes) if meshes else None
    rig = registry.get("rigs", {}).get(cid)
    bmap = registry.get("bone_maps", {}).get(cid, {})

    if face is not None and face.has_any():
        use_visemes = bool(face.find("viseme_aa"))
        expr_channels = sorted({k for v in EXPRESSIONS.values() for k in v})
        # Expressions (held, with 6-frame transitions).
        prev = {}
        for frame, expr in expressions:
            w = _expression_weights(expr)
            if int(frame) - 6 > f0:
                face.key(int(frame) - 6, prev, expr_channels)  # hold previous, then blend
            face.key(int(frame), w, expr_channels)
            prev = w
        # Blinks.
        for b in blinks:
            face.key(b, {"eyeBlinkLeft": 0.0, "eyeBlinkRight": 0.0}, ["eyeBlinkLeft", "eyeBlinkRight"])
            face.key(b + 2, {"eyeBlinkLeft": 1.0, "eyeBlinkRight": 1.0}, ["eyeBlinkLeft", "eyeBlinkRight"])
            face.key(b + 5, {"eyeBlinkLeft": 0.0, "eyeBlinkRight": 0.0}, ["eyeBlinkLeft", "eyeBlinkRight"])
        # Lip-sync.
        if cues:
            if use_visemes:
                channels = [v[0] for v in VISEMES.values()]
                for c in cues:
                    vis = VISEMES.get(c["shape"], VISEMES["X"])[0]
                    face.key(int(c["frame_start"]), {vis: 1.0}, channels)
                face.key(int(cues[-1]["frame_end"]), {}, channels)
            else:
                channels = sorted({k for v in VISEMES.values() for k in v[1]})
                for c in cues:
                    face.key(int(c["frame_start"]), VISEMES.get(c["shape"], VISEMES["X"])[1], channels)
                face.key(int(cues[-1]["frame_end"]), {}, channels)
        return

    # Jaw-bone fallback for rigs without blendshapes.
    jaw = rig.pose.bones.get(bmap.get("jaw", "")) if rig is not None and bmap.get("jaw") else None
    if jaw is not None and cues:
        rest = rig.data.bones[jaw.name].matrix_local.to_3x3()
        jaw.rotation_mode = "QUATERNION"
        for c in cues + [{"frame_start": cues[-1]["frame_end"], "shape": "X"}]:
            openness = VISEMES.get(c["shape"], VISEMES["X"])[2]
            r = Euler((math.radians(18.0 * openness), 0.0, 0.0), "XYZ").to_matrix()
            jaw.rotation_quaternion = (rest.inverted() @ r @ rest).to_quaternion()
            jaw.keyframe_insert(data_path="rotation_quaternion", frame=int(c["frame_start"]))

    # SceneForge stand-in rig: brows + mouth object.
    mouth = registry.get("mouth_objects", {}).get(cid)
    if mouth is not None:
        base = tuple(mouth.scale)
        seq = cues or [{"frame_start": f0, "shape": "X"}]
        for c in seq + [{"frame_start": seq[-1].get("frame_end", f1), "shape": "X"}]:
            openness = VISEMES.get(c["shape"], VISEMES["X"])[2]
            mouth.scale = (base[0] * (1.0 - 0.3 * openness), base[1], base[2] * (1.0 + 4.0 * openness))
            mouth.keyframe_insert(data_path="scale", frame=int(c["frame_start"]))
    if rig is not None:
        for frame, expr in expressions:
            w = _expression_weights(expr)
            lift = 0.02 * (w.get("browInnerUp", 0.0) + w.get("browOuterUpLeft", 0.0)) - 0.012 * w.get("browDownLeft", 0.0)
            tilt = 0.2 * w.get("browDownLeft", 0.0) - 0.2 * w.get("browInnerUp", 0.0)
            for side, sign in (("brow_L", 1.0), ("brow_R", -1.0)):
                pb = rig.pose.bones.get(bmap.get(side, side))
                if pb is None:
                    continue
                pb.rotation_mode = "XYZ"
                pb.location = (0.0, 0.0, lift)
                pb.rotation_euler = (0.0, sign * tilt, 0.0)
                pb.keyframe_insert(data_path="location", frame=int(frame))
                pb.keyframe_insert(data_path="rotation_euler", frame=int(frame))
