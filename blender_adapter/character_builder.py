"""Procedural rigged character & prop builder for Blender 4.x / 5.x."""

import math
import bpy
from mathutils import Vector

import assets_runtime
import humanoid


def make_pbr_material(name: str, color, roughness: float = 0.5, metallic: float = 0.0,
                      emission_color=None, emission_strength: float = 0.0, subsurface: float = 0.0):
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = None
    for node in nt.nodes:
        if node.type == "BSDF_PRINCIPLED":
            bsdf = node
            break
    if bsdf is None:
        bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")

    rgba = tuple(color) if len(color) == 4 else (color[0], color[1], color[2], 1.0)
    bsdf.inputs["Base Color"].default_value = rgba
    if "Roughness" in bsdf.inputs:
        bsdf.inputs["Roughness"].default_value = float(roughness)
    if "Metallic" in bsdf.inputs:
        bsdf.inputs["Metallic"].default_value = float(metallic)
    if "Subsurface Weight" in bsdf.inputs and subsurface > 0.0:
        bsdf.inputs["Subsurface Weight"].default_value = float(subsurface)
    if emission_strength > 0.0 and "Emission Strength" in bsdf.inputs:
        em_rgba = tuple(emission_color) if emission_color else rgba
        if len(em_rgba) == 3:
            em_rgba = (em_rgba[0], em_rgba[1], em_rgba[2], 1.0)
        bsdf.inputs["Emission Color"].default_value = em_rgba
        bsdf.inputs["Emission Strength"].default_value = float(emission_strength)
    return mat


def _add_part(name: str, primitive: str, location, scale, rotation=(0.0, 0.0, 0.0),
              mat=None, parent_armature=None, bone_name: str = None):
    if primitive == "cube":
        bpy.ops.mesh.primitive_cube_add(size=1.0, location=location, rotation=rotation)
    elif primitive == "sphere":
        bpy.ops.mesh.primitive_uv_sphere_add(segments=16, ring_count=12, radius=0.5, location=location, rotation=rotation)
    elif primitive == "cylinder":
        bpy.ops.mesh.primitive_cylinder_add(vertices=16, radius=0.5, depth=1.0, location=location, rotation=rotation)
    elif primitive == "cone":
        bpy.ops.mesh.primitive_cone_add(vertices=12, radius1=0.5, radius2=0.08, depth=1.0, location=location, rotation=rotation)
    else:
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=0.5, location=location, rotation=rotation)

    obj = bpy.context.active_object
    obj.name = name
    obj.scale = scale
    bpy.ops.object.shade_smooth()
    if mat is not None:
        obj.data.materials.append(mat)

    if parent_armature is not None and bone_name is not None:
        # Limb segments follow their bone's direction exactly.
        bone = parent_armature.data.bones.get(bone_name)
        if primitive == "cylinder" and bone is not None and any(
            k in bone_name for k in ("arm", "leg", "shin")
        ):
            m3 = parent_armature.matrix_world.to_3x3()
            direction = m3 @ (bone.tail_local - bone.head_local)
            if direction.length > 1e-6:
                obj.rotation_mode = "QUATERNION"
                obj.rotation_quaternion = Vector((0.0, 0.0, -1.0)).rotation_difference(direction.normalized())
                mid = parent_armature.matrix_world @ ((bone.head_local + bone.tail_local) * 0.5)
                obj.location = mid
        # Bone parenting is relative to the bone's TAIL; keep the exact world
        # transform by re-applying it after parenting.
        bpy.context.view_layer.update()
        world = obj.matrix_world.copy()
        obj.parent = parent_armature
        obj.parent_type = "BONE"
        obj.parent_bone = bone_name
        bpy.context.view_layer.update()
        obj.matrix_world = world
    return obj


def _build_armature(name: str, bones_def: list[tuple], location, rotation):
    arm_data = bpy.data.armatures.new(name + "_Armature")
    arm_obj = bpy.data.objects.new(name, arm_data)
    bpy.context.collection.objects.link(arm_obj)
    arm_obj.location = location
    arm_obj.rotation_euler = rotation

    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="EDIT")
    eb = arm_data.edit_bones
    created = {}
    for bname, head, tail, parent_name in bones_def:
        bone = eb.new(bname)
        bone.head = head
        bone.tail = tail
        if parent_name and parent_name in created:
            bone.parent = created[parent_name]
        created[bname] = bone
    bpy.ops.object.mode_set(mode="OBJECT")
    return arm_obj


def _register(registry: dict, cid: str, root, rig, face_meshes, bone_map, profile):
    registry["characters"][cid] = root
    registry.setdefault("rigs", {})[cid] = rig
    registry.setdefault("face_meshes", {})[cid] = face_meshes
    registry.setdefault("bone_maps", {})[cid] = bone_map
    registry.setdefault("rig_profiles", {})[cid] = profile


def import_character_model(op: dict, registry: dict):
    """Import a professional rigged character (GLB/glTF/FBX/BLEND/USD)."""
    cid = op["character_id"]
    model = op["model"]
    path = assets_runtime.resolve(model["asset_id"], model.get("entry"))
    coll, objs = assets_runtime.import_model(path, f"CHR_{cid}")
    if not objs:
        raise RuntimeError(f"character model for {cid} imported no objects: {path}")

    armatures = sorted((o for o in objs if o.type == "ARMATURE"), key=lambda a: len(a.data.bones), reverse=True)
    rig = armatures[0] if armatures else None

    # A clean root empty owns placement/root motion; the rig keeps its pose.
    root = bpy.data.objects.new(f"CHR_ROOT_{cid}", None)
    coll.objects.link(root)
    for o in objs:
        if o.parent is None:
            o.parent = root

    target_h = float(op.get("height_meters") or 0.0) * float(op.get("scale", 1.0))
    lo, hi = assets_runtime.world_bbox(objs)
    if lo is not None:
        height = max(1e-4, hi.z - lo.z)
        if model.get("normalize_height", True) and target_h > 0.05:
            k = target_h / height
            root.scale = (k, k, k)
            bpy.context.view_layer.update()
            lo, hi = assets_runtime.world_bbox(objs)
        # centre on XY origin and put the feet on the ground plane
        root.location = (-(lo.x + hi.x) / 2.0, -(lo.y + hi.y) / 2.0, -lo.z)
        bpy.context.view_layer.update()
        # bake that offset into children so the root sits at the character's feet
        offset = Vector(root.location)
        for o in objs:
            if o.parent == root:
                o.location = o.location + Vector((offset.x / root.scale.x, offset.y / root.scale.y, offset.z / root.scale.z))
        root.location = (0.0, 0.0, 0.0)

    pos = op.get("initial_position", [0.0, 0.0, 0.0])
    rot = op.get("initial_rotation", [0.0, 0.0, 0.0])
    root.location = tuple(pos)
    root.rotation_euler = tuple(rot)

    face_meshes = [
        o for o in objs
        if o.type == "MESH" and o.data.shape_keys is not None and len(o.data.shape_keys.key_blocks) > 1
    ]
    bone_map = humanoid.resolve_bone_map(rig, model.get("bone_map") or {}) if rig else {}
    profile = model.get("rig_profile", "auto")
    if profile == "auto" and rig is not None:
        profile = humanoid.detect_rig_profile(rig)

    for o in objs:
        if o.type == "MESH":
            o.visible_shadow = True
    _register(registry, cid, root, rig, face_meshes, bone_map, profile)
    print(f"[sceneforge] imported character {cid}: rig={profile} bones={len(bone_map)} face_meshes={len(face_meshes)}")
    return root


def create_character(op: dict, registry: dict):
    if op.get("model"):
        return import_character_model(op, registry)
    cid = op["character_id"]
    scale = float(op.get("scale", 1.0))
    build = float(op.get("build_factor", 1.0))
    pos = tuple(op.get("initial_position", [0.0, 0.0, 0.0]))
    rot = tuple(op.get("initial_rotation", [0.0, 0.0, 0.0]))
    rig_type = op.get("rig_type", "biped_hero")
    archetype = op.get("archetype", "humanoid").lower()

    skin_mat = make_pbr_material(f"{cid}_skin", op["skin_color"], roughness=0.45, subsurface=0.12)
    outfit_mat = make_pbr_material(f"{cid}_outfit", op["primary_outfit_color"], roughness=0.58, metallic=0.1)
    accent_mat = make_pbr_material(
        f"{cid}_accent",
        op["accent_color"],
        roughness=0.35,
        metallic=0.35,
        emission_color=op["accent_color"],
        emission_strength=1.8 if "creature" in rig_type or "creature" in archetype else 0.0,
    )
    hair_mat = make_pbr_material(f"{cid}_hair", op["hair_color"], roughness=0.6)
    eye_mat = make_pbr_material(
        f"{cid}_eye",
        [0.95, 0.96, 0.98, 1.0] if "creature" not in rig_type else [0.35, 0.92, 1.0, 1.0],
        roughness=0.2,
        emission_color=[0.35, 0.92, 1.0, 1.0],
        emission_strength=4.0 if "creature" in rig_type else 0.0,
    )
    pupil_mat = make_pbr_material(f"{cid}_pupil", [0.04, 0.04, 0.06, 1.0], roughness=0.1)

    if "creature" in rig_type or "colossus" in rig_type or "creature" in archetype:
        return _build_colossus_creature(
            cid, pos, rot, scale, build, skin_mat, outfit_mat, accent_mat, eye_mat, registry
        )

    # Stylized Biped Hero Rig
    s = scale
    b = build
    bones_def = [
        ("root", (0, 0, 0.0), (0, 0, 0.25 * s), None),
        ("pelvis", (0, 0, 0.88 * s), (0, 0, 1.02 * s), "root"),
        ("spine", (0, 0, 1.02 * s), (0, 0, 1.38 * s), "pelvis"),
        ("neck", (0, 0, 1.38 * s), (0, 0, 1.48 * s), "spine"),
        ("head", (0, 0, 1.48 * s), (0, 0, 1.72 * s), "neck"),
        ("brow_L", (-0.055 * s, -0.11 * s, 1.63 * s), (-0.02 * s, -0.11 * s, 1.63 * s), "head"),
        ("brow_R", (0.055 * s, -0.11 * s, 1.63 * s), (0.02 * s, -0.11 * s, 1.63 * s), "head"),
        ("arm_L", (-0.22 * s * b, 0, 1.35 * s), (-0.42 * s * b, 0, 1.12 * s), "spine"),
        ("forearm_L", (-0.42 * s * b, 0, 1.12 * s), (-0.50 * s * b, -0.08 * s, 0.88 * s), "arm_L"),
        ("arm_R", (0.22 * s * b, 0, 1.35 * s), (0.42 * s * b, 0, 1.12 * s), "spine"),
        ("forearm_R", (0.42 * s * b, 0, 1.12 * s), (0.50 * s * b, -0.08 * s, 0.88 * s), "arm_R"),
        ("leg_L", (-0.11 * s, 0, 0.88 * s), (-0.12 * s, 0, 0.45 * s), "pelvis"),
        ("shin_L", (-0.12 * s, 0, 0.45 * s), (-0.12 * s, 0, 0.04 * s), "leg_L"),
        ("leg_R", (0.11 * s, 0, 0.88 * s), (0.12 * s, 0, 0.45 * s), "pelvis"),
        ("shin_R", (0.12 * s, 0, 0.45 * s), (0.12 * s, 0, 0.04 * s), "leg_R"),
    ]
    arm = _build_armature(f"Rig_{cid}", bones_def, pos, rot)

    def wp(lx, ly, lz):
        return (pos[0] + lx, pos[1] + ly, pos[2] + lz)

    # Torso & tunic
    _add_part(f"{cid}_pelvis", "cylinder", wp(0, 0, 0.92 * s), (0.28 * s * b, 0.20 * s, 0.22 * s), mat=outfit_mat, parent_armature=arm, bone_name="pelvis")
    _add_part(f"{cid}_chest", "cylinder", wp(0, 0, 1.20 * s), (0.34 * s * b, 0.22 * s, 0.36 * s), mat=outfit_mat, parent_armature=arm, bone_name="spine")
    _add_part(f"{cid}_belt", "cylinder", wp(0, 0, 0.98 * s), (0.30 * s * b, 0.22 * s, 0.06 * s), mat=accent_mat, parent_armature=arm, bone_name="pelvis")

    # Optional cloak / cape
    accessories = [a.lower() for a in op.get("accessories", [])]
    if any("cape" in a or "cloak" in a or "angavastram" in a for a in accessories):
        _add_part(f"{cid}_cape", "cube", wp(0, 0.14 * s, 1.06 * s), (0.42 * s, 0.05 * s, 0.68 * s), rotation=(0.15, 0.0, 0.0), mat=accent_mat, parent_armature=arm, bone_name="spine")

    # Head, hair, eyes & brows
    _add_part(f"{cid}_head", "sphere", wp(0, 0, 1.59 * s), (0.22 * s, 0.24 * s, 0.26 * s), mat=skin_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_hair", "sphere", wp(0, 0.02 * s, 1.65 * s), (0.24 * s, 0.25 * s, 0.20 * s), mat=hair_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_eye_L", "sphere", wp(-0.048 * s, -0.105 * s, 1.59 * s), (0.036 * s, 0.025 * s, 0.036 * s), mat=eye_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_eye_R", "sphere", wp(0.048 * s, -0.105 * s, 1.59 * s), (0.036 * s, 0.025 * s, 0.036 * s), mat=eye_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_pupil_L", "sphere", wp(-0.048 * s, -0.118 * s, 1.59 * s), (0.018 * s, 0.015 * s, 0.018 * s), mat=pupil_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_pupil_R", "sphere", wp(0.048 * s, -0.118 * s, 1.59 * s), (0.018 * s, 0.015 * s, 0.018 * s), mat=pupil_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_brow_L", "cube", wp(-0.048 * s, -0.115 * s, 1.63 * s), (0.055 * s, 0.015 * s, 0.014 * s), mat=hair_mat, parent_armature=arm, bone_name="brow_L")
    _add_part(f"{cid}_brow_R", "cube", wp(0.048 * s, -0.115 * s, 1.63 * s), (0.055 * s, 0.015 * s, 0.014 * s), mat=hair_mat, parent_armature=arm, bone_name="brow_R")

    if any("crown" in a or "feather" in a for a in accessories):
        _add_part(f"{cid}_crown", "cone", wp(0, 0, 1.78 * s), (0.14 * s, 0.14 * s, 0.16 * s), mat=accent_mat, parent_armature=arm, bone_name="head")

    # Arms & Legs
    _add_part(f"{cid}_arm_L", "cylinder", wp(-0.32 * s * b, 0, 1.24 * s), (0.10 * s, 0.10 * s, 0.30 * s), rotation=(0, -0.5, 0), mat=outfit_mat, parent_armature=arm, bone_name="arm_L")
    _add_part(f"{cid}_forearm_L", "cylinder", wp(-0.46 * s * b, -0.04 * s, 1.00 * s), (0.085 * s, 0.085 * s, 0.28 * s), rotation=(0.25, -0.3, 0), mat=skin_mat, parent_armature=arm, bone_name="forearm_L")
    _add_part(f"{cid}_arm_R", "cylinder", wp(0.32 * s * b, 0, 1.24 * s), (0.10 * s, 0.10 * s, 0.30 * s), rotation=(0, 0.5, 0), mat=outfit_mat, parent_armature=arm, bone_name="arm_R")
    _add_part(f"{cid}_forearm_R", "cylinder", wp(0.46 * s * b, -0.04 * s, 1.00 * s), (0.085 * s, 0.085 * s, 0.28 * s), rotation=(0.25, 0.3, 0), mat=skin_mat, parent_armature=arm, bone_name="forearm_R")

    _add_part(f"{cid}_leg_L", "cylinder", wp(-0.11 * s, 0, 0.67 * s), (0.13 * s, 0.13 * s, 0.44 * s), mat=outfit_mat, parent_armature=arm, bone_name="leg_L")
    _add_part(f"{cid}_shin_L", "cylinder", wp(-0.12 * s, 0, 0.24 * s), (0.10 * s, 0.10 * s, 0.44 * s), mat=accent_mat, parent_armature=arm, bone_name="shin_L")
    _add_part(f"{cid}_leg_R", "cylinder", wp(0.11 * s, 0, 0.67 * s), (0.13 * s, 0.13 * s, 0.44 * s), mat=outfit_mat, parent_armature=arm, bone_name="leg_R")
    _add_part(f"{cid}_shin_R", "cylinder", wp(0.12 * s, 0, 0.24 * s), (0.10 * s, 0.10 * s, 0.44 * s), mat=accent_mat, parent_armature=arm, bone_name="shin_R")
    mouth = _add_part(f"{cid}_mouth", "sphere", wp(0, -0.112 * s, 1.515 * s), (0.05 * s, 0.012 * s, 0.012 * s), mat=pupil_mat, parent_armature=arm, bone_name="head")

    _register(registry, cid, arm, arm, [], humanoid.resolve_bone_map(arm), "sceneforge_procedural")
    registry.setdefault("mouth_objects", {})[cid] = mouth
    return arm


def _build_colossus_creature(cid, pos, rot, scale, build, skin_mat, outfit_mat, accent_mat, eye_mat, registry):
    s = scale
    b = build
    bones_def = [
        ("root", (0, 0, 0), (0, 0, 0.4 * s), None),
        ("spine", (0, 0, 0.8 * s), (0, 0, 1.65 * s), "root"),
        ("head", (0, -0.15 * s, 1.65 * s), (0, -0.25 * s, 2.05 * s), "spine"),
        ("arm_L", (-0.55 * s * b, 0, 1.55 * s), (-0.95 * s * b, -0.1 * s, 0.95 * s), "spine"),
        ("arm_R", (0.55 * s * b, 0, 1.55 * s), (0.95 * s * b, -0.1 * s, 0.95 * s), "spine"),
        ("leg_L", (-0.30 * s, 0, 0.85 * s), (-0.32 * s, 0, 0.05 * s), "root"),
        ("leg_R", (0.30 * s, 0, 0.85 * s), (0.32 * s, 0, 0.05 * s), "root"),
    ]
    arm = _build_armature(f"Rig_{cid}", bones_def, pos, rot)

    def wp(lx, ly, lz):
        return (pos[0] + lx, pos[1] + ly, pos[2] + lz)

    _add_part(f"{cid}_torso", "ico", wp(0, 0, 1.28 * s), (0.95 * s * b, 0.72 * s, 0.92 * s), mat=outfit_mat, parent_armature=arm, bone_name="spine")
    _add_part(f"{cid}_rune_core", "sphere", wp(0, -0.35 * s, 1.32 * s), (0.28 * s, 0.14 * s, 0.32 * s), mat=accent_mat, parent_armature=arm, bone_name="spine")
    _add_part(f"{cid}_head", "ico", wp(0, -0.22 * s, 1.85 * s), (0.52 * s, 0.56 * s, 0.50 * s), mat=skin_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_eye_L", "sphere", wp(-0.14 * s, -0.45 * s, 1.88 * s), (0.09 * s, 0.06 * s, 0.07 * s), mat=eye_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_eye_R", "sphere", wp(0.14 * s, -0.45 * s, 1.88 * s), (0.09 * s, 0.06 * s, 0.07 * s), mat=eye_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_horn_L", "cone", wp(-0.28 * s, -0.10 * s, 2.25 * s), (0.14 * s, 0.14 * s, 0.58 * s), rotation=(0.25, -0.45, 0), mat=accent_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_horn_R", "cone", wp(0.28 * s, -0.10 * s, 2.25 * s), (0.14 * s, 0.14 * s, 0.58 * s), rotation=(0.25, 0.45, 0), mat=accent_mat, parent_armature=arm, bone_name="head")
    _add_part(f"{cid}_arm_L", "cylinder", wp(-0.75 * s * b, -0.05 * s, 1.25 * s), (0.28 * s, 0.28 * s, 0.85 * s), rotation=(0.1, -0.35, 0), mat=skin_mat, parent_armature=arm, bone_name="arm_L")
    _add_part(f"{cid}_arm_R", "cylinder", wp(0.75 * s * b, -0.05 * s, 1.25 * s), (0.28 * s, 0.28 * s, 0.85 * s), rotation=(0.1, 0.35, 0), mat=skin_mat, parent_armature=arm, bone_name="arm_R")
    _add_part(f"{cid}_leg_L", "cylinder", wp(-0.30 * s, 0, 0.45 * s), (0.34 * s, 0.34 * s, 0.85 * s), mat=skin_mat, parent_armature=arm, bone_name="leg_L")
    _add_part(f"{cid}_leg_R", "cylinder", wp(0.30 * s, 0, 0.45 * s), (0.34 * s, 0.34 * s, 0.85 * s), mat=skin_mat, parent_armature=arm, bone_name="leg_R")

    bone_map = {"hips": "root", "spine": "spine", "chest": "spine", "head": "head",
                "upper_arm_L": "arm_L", "upper_arm_R": "arm_R", "thigh_L": "leg_L", "thigh_R": "leg_R"}
    _register(registry, cid, arm, arm, [], bone_map, "sceneforge_creature")
    return arm


def _attach_model_prop(op: dict, registry: dict):
    pid = op["prop_id"]
    model = op["model"]
    path = assets_runtime.resolve(model["asset_id"], model.get("entry"))
    coll, objs = assets_runtime.import_model(path, f"PROP_{pid}")
    holder = bpy.data.objects.new(f"PROP_{pid}", None)
    coll.objects.link(holder)
    for o in objs:
        if o.parent is None:
            o.parent = holder
    sc = float(op.get("scale", 1.0))
    holder.scale = (sc, sc, sc)
    holder.location = tuple(op.get("position", [0.0, 0.0, 0.0]))
    _parent_prop_if_requested(holder, op, registry)
    return holder


def attach_prop(op: dict, registry: dict):
    if op.get("model"):
        return _attach_model_prop(op, registry)
    pid = op["prop_id"]
    kind = op.get("kind", "prop").lower()
    scale = float(op.get("scale", 1.0))
    color = op.get("color") or [0.78, 0.65, 0.35, 1.0]
    mat = make_pbr_material(f"{pid}_mat", color, roughness=0.35, metallic=0.6)
    pos = tuple(op.get("position", [0.0, 0.0, 1.0]))

    if "flute" in kind:
        bpy.ops.mesh.primitive_cylinder_add(vertices=14, radius=0.022 * scale, depth=0.52 * scale, location=pos, rotation=(0.0, math.pi / 2.0, 0.2))
    elif "sword" in kind:
        bpy.ops.mesh.primitive_cube_add(size=1.0, location=pos, rotation=(0.2, 0.0, 0.0))
        obj = bpy.context.active_object
        obj.scale = (0.04 * scale, 0.10 * scale, 0.85 * scale)
        obj.name = pid
        obj.data.materials.append(mat)
        _parent_prop_if_requested(obj, op, registry)
        return obj
    else:
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=0.18 * scale, location=pos)

    obj = bpy.context.active_object
    obj.name = pid
    obj.data.materials.append(mat)
    _parent_prop_if_requested(obj, op, registry)
    return obj


def _parent_prop_if_requested(obj, op: dict, registry: dict):
    target_cid = op.get("attach_to_character")
    if not target_cid or target_cid not in registry["characters"]:
        return
    rig = registry.get("rigs", {}).get(target_cid)
    bmap = registry.get("bone_maps", {}).get(target_cid, {})
    bone_name = bmap.get("hand_R") or bmap.get("forearm_R") or bmap.get("chest") or bmap.get("spine")
    if rig is not None and bone_name:
        obj.parent = rig
        obj.parent_type = "BONE"
        obj.parent_bone = bone_name
        obj.location = (0.0, 0.0, 0.0) if op.get("model") else (0.0, -0.15, 0.05)
    else:
        obj.parent = registry["characters"][target_cid]
