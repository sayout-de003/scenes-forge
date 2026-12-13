"""Canonical humanoid skeleton mapping.

Maps canonical roles (hips, spine, chest, neck, head, upper_arm_L, ...) onto
the actual bone names of common production rigs so SceneForge motion,
retargeting and facial control work on imported characters:

  * Mixamo            (mixamorig:Hips, mixamorig:LeftArm, ...)
  * Rigify            (DEF-spine, DEF-upper_arm.L, ... / ORG- / control bones)
  * Unreal / UE5      (pelvis, spine_01, upperarm_l, ...)
  * Character Creator (CC_Base_Hip, CC_Base_L_Upperarm, ...)
  * MPFB / MakeHuman  (pelvis / spine03 / upperarm01.L ...)
  * VRM / generic     (Hips, Spine, LeftUpperArm, ...)
  * SceneForge procedural stand-in rig
"""

import re

ROLES = [
    "hips", "spine", "chest", "neck", "head",
    "shoulder_L", "upper_arm_L", "forearm_L", "hand_L",
    "shoulder_R", "upper_arm_R", "forearm_R", "hand_R",
    "thigh_L", "shin_L", "foot_L",
    "thigh_R", "shin_R", "foot_R",
    "jaw", "eye_L", "eye_R", "brow_L", "brow_R",
]

# Ordered candidates per role (first match wins). Matching is
# case-insensitive and ignores common namespace prefixes.
CANDIDATES = {
    "hips": ["hips", "pelvis", "hip", "cc_base_hip", "root_pelvis", "def-spine", "spine_root"],
    "spine": ["spine", "spine_01", "spine01", "spine1", "def-spine.001", "cc_base_waist", "spine_lower", "abdomen"],
    "chest": ["spine2", "spine_03", "spine_02", "chest", "upperchest", "upper_chest", "spine03", "def-spine.003",
              "def-spine.002", "cc_base_spine02", "cc_base_spine01"],
    "neck": ["neck", "neck_01", "neck01", "def-spine.004", "def-neck", "cc_base_necktwist01"],
    "head": ["head", "def-spine.006", "def-head", "cc_base_head"],
    "shoulder_L": ["leftshoulder", "clavicle_l", "shoulder.l", "def-shoulder.l", "cc_base_l_clavicle", "clavicle.l"],
    "upper_arm_L": ["leftarm", "upperarm_l", "upper_arm.l", "def-upper_arm.l", "upperarm01.l", "cc_base_l_upperarm",
                    "leftupperarm", "arm_l"],
    "forearm_L": ["leftforearm", "lowerarm_l", "forearm.l", "def-forearm.l", "lowerarm01.l", "cc_base_l_forearm",
                  "leftlowerarm", "forearm_l"],
    "hand_L": ["lefthand", "hand_l", "hand.l", "def-hand.l", "wrist.l", "cc_base_l_hand"],
    "shoulder_R": ["rightshoulder", "clavicle_r", "shoulder.r", "def-shoulder.r", "cc_base_r_clavicle", "clavicle.r"],
    "upper_arm_R": ["rightarm", "upperarm_r", "upper_arm.r", "def-upper_arm.r", "upperarm01.r", "cc_base_r_upperarm",
                    "rightupperarm", "arm_r"],
    "forearm_R": ["rightforearm", "lowerarm_r", "forearm.r", "def-forearm.r", "lowerarm01.r", "cc_base_r_forearm",
                  "rightlowerarm", "forearm_r"],
    "hand_R": ["righthand", "hand_r", "hand.r", "def-hand.r", "wrist.r", "cc_base_r_hand"],
    "thigh_L": ["leftupleg", "thigh_l", "thigh.l", "def-thigh.l", "upperleg01.l", "cc_base_l_thigh", "leftupperleg",
                "leg_l"],
    "shin_L": ["leftleg", "calf_l", "shin.l", "def-shin.l", "lowerleg01.l", "cc_base_l_calf", "leftlowerleg", "shin_l"],
    "foot_L": ["leftfoot", "foot_l", "foot.l", "def-foot.l", "cc_base_l_foot"],
    "thigh_R": ["rightupleg", "thigh_r", "thigh.r", "def-thigh.r", "upperleg01.r", "cc_base_r_thigh", "rightupperleg",
                "leg_r"],
    "shin_R": ["rightleg", "calf_r", "shin.r", "def-shin.r", "lowerleg01.r", "cc_base_r_calf", "rightlowerleg", "shin_r"],
    "foot_R": ["rightfoot", "foot_r", "foot.r", "def-foot.r", "cc_base_r_foot"],
    "jaw": ["jaw", "def-jaw", "cc_base_jawroot", "jaw_master", "mandible"],
    "eye_L": ["lefteye", "eye_l", "eye.l", "def-eye.l", "cc_base_l_eye"],
    "eye_R": ["righteye", "eye_r", "eye.r", "def-eye.r", "cc_base_r_eye"],
    "brow_L": ["brow_l", "brow.l", "brow.t.l", "def-brow.t.l.002"],
    "brow_R": ["brow_r", "brow.r", "brow.t.r", "def-brow.t.r.002"],
}

# SceneForge procedural rig bone names.
PROCEDURAL = {
    "hips": "pelvis", "spine": "spine", "chest": "spine", "neck": "neck", "head": "head",
    "upper_arm_L": "arm_L", "forearm_L": "forearm_L", "upper_arm_R": "arm_R", "forearm_R": "forearm_R",
    "thigh_L": "leg_L", "shin_L": "shin_L", "thigh_R": "leg_R", "shin_R": "shin_R",
    "brow_L": "brow_L", "brow_R": "brow_R",
}

def _norm(name: str) -> str:
    n = name.lower().strip()
    n = re.sub(r"^mixamorig\d*[:_]", "", n)
    n = re.sub(r"^(armature|rig)[:_|]", "", n)
    return n.replace(" ", "")


def resolve_bone_map(armature_obj, overrides: dict | None = None) -> dict:
    """Return {role: bone_name} for every role found on the armature."""
    bones = list(armature_obj.data.bones.keys())
    names = {b: _norm(b) for b in bones}
    full = {b: b.lower() for b in bones}
    result = {}

    if "pelvis" in bones and "arm_L" in bones and "shin_R" in bones:
        result.update({r: b for r, b in PROCEDURAL.items() if b in bones})

    for role in ROLES:
        if role in result:
            continue
        for cand in CANDIDATES.get(role, []):
            match = next((b for b, n in names.items() if n == cand or full[b] == cand), None)
            if match:
                result[role] = match
                break

    for role, bone in (overrides or {}).items():
        if bone in bones:
            result[role] = bone
    return result


def detect_rig_profile(armature_obj) -> str:
    bones = [b.lower() for b in armature_obj.data.bones.keys()]
    if any(b.startswith("mixamorig") for b in bones):
        return "mixamo"
    if any(b.startswith("def-") for b in bones):
        return "rigify"
    if any(b.startswith("cc_base_") for b in bones):
        return "character_creator"
    if "pelvis" in bones and "spine_01" in bones:
        return "unreal"
    if "arm_l" in bones and "shin_r" in bones:
        return "sceneforge_procedural"
    return "custom"
