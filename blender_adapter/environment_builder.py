"""Deterministic procedural environment builder for Blender 4.x / 5.x."""

import math
import random
import bpy

from character_builder import make_pbr_material
import assets_runtime


def _terrain_height(x: float, y: float, seed: int, var: float) -> float:
    dist = math.hypot(x, y)  # keep the hero mark (origin) flat
    if dist <= 2.2:
        return 0.0
    fade = min(1.0, (dist - 2.2) / 3.0)
    return fade * var * 0.45 * math.sin(x * 0.4 + seed) * math.cos(y * 0.35)


def setup_hdri_world(hdri: dict, registry: dict):
    path = assets_runtime.resolve(hdri["asset_id"], hdri.get("entry"), role="environment")
    world = bpy.context.scene.world or bpy.data.worlds.new("SceneForgeWorld")
    bpy.context.scene.world = world
    world.use_nodes = True
    nt = world.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    mapping.inputs["Rotation"].default_value[2] = math.radians(float(hdri.get("rotation_deg", 0.0)))
    env = nt.nodes.new("ShaderNodeTexEnvironment")
    env.image = bpy.data.images.load(path, check_existing=True)
    bg = nt.nodes.new("ShaderNodeBackground")
    bg.inputs["Strength"].default_value = float(hdri.get("strength", 1.0))
    out = nt.nodes.new("ShaderNodeOutputWorld")
    nt.links.new(coord.outputs["Generated"], mapping.inputs["Vector"])
    nt.links.new(mapping.outputs["Vector"], env.inputs["Vector"])
    nt.links.new(env.outputs["Color"], bg.inputs["Color"])
    nt.links.new(bg.outputs["Background"], out.inputs["Surface"])
    registry["hdri_world"] = True


def pbr_texture_material(name: str, asset_id: str, scale: float):
    """Principled BSDF fed by a downloaded PBR texture set."""
    maps = assets_runtime.roles(asset_id)
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
    coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (scale, scale, scale)
    nt.links.new(coord.outputs["UV"], mapping.inputs["Vector"])

    def tex(role, non_color):
        if role not in maps:
            return None
        node = nt.nodes.new("ShaderNodeTexImage")
        node.image = bpy.data.images.load(maps[role], check_existing=True)
        if non_color:
            node.image.colorspace_settings.name = "Non-Color"
        nt.links.new(mapping.outputs["Vector"], node.inputs["Vector"])
        return node

    diff = tex("diffuse", False)
    if diff is not None:
        ao = tex("ao", True)
        if ao is not None:
            mix = nt.nodes.new("ShaderNodeMix")
            mix.data_type = "RGBA"
            mix.blend_type = "MULTIPLY"
            mix.inputs["Factor"].default_value = 0.6
            nt.links.new(diff.outputs["Color"], mix.inputs["A"])
            nt.links.new(ao.outputs["Color"], mix.inputs["B"])
            nt.links.new(mix.outputs["Result"], bsdf.inputs["Base Color"])
        else:
            nt.links.new(diff.outputs["Color"], bsdf.inputs["Base Color"])
    rough = tex("roughness", True)
    if rough is not None:
        nt.links.new(rough.outputs["Color"], bsdf.inputs["Roughness"])
    nrm = tex("normal", True)
    if nrm is not None:
        nmap = nt.nodes.new("ShaderNodeNormalMap")
        nt.links.new(nrm.outputs["Color"], nmap.inputs["Color"])
        nt.links.new(nmap.outputs["Normal"], bsdf.inputs["Normal"])
    disp = tex("displacement", True)
    if disp is not None:
        dnode = nt.nodes.new("ShaderNodeDisplacement")
        dnode.inputs["Scale"].default_value = 0.08
        nt.links.new(disp.outputs["Color"], dnode.inputs["Height"])
        nt.links.new(dnode.outputs["Displacement"], out.inputs["Displacement"])
        if hasattr(mat, "displacement_method"):
            mat.displacement_method = "BUMP"
    return mat


def scatter_models(scatters: list, seed: int, terrain_var: float, registry: dict):
    cache = registry.setdefault("model_templates", {})
    for si, sc in enumerate(scatters):
        model = sc["model"]
        tpl = assets_runtime.model_template(model["asset_id"], model.get("entry"), cache)
        rng = random.Random(seed * 1000 + si + int(sc.get("seed_offset", 0)))
        x0, y0, x1, y1 = sc.get("area", [-18.0, -4.0, 18.0, 26.0])
        clear = float(sc.get("clear_radius", 2.5))
        placed, attempts = 0, 0
        count = int(sc.get("count", 20))
        if registry.get("profile") == "fast_cpu":
            count = max(1, int(count * 0.4))
        while placed < count and attempts < count * 20:
            attempts += 1
            x, y = rng.uniform(x0, x1), rng.uniform(y0, y1)
            # keep the hero mark and the camera corridor (y < 0, |x| small) clear
            if math.hypot(x, y) < clear or (y < 1.0 and abs(x) < clear):
                continue
            z = _terrain_height(x, y, seed, terrain_var)
            s = rng.uniform(float(sc.get("min_scale", 0.8)), float(sc.get("max_scale", 1.25)))
            assets_runtime.instance(tpl, f"Scatter_{si}_{placed}", (x, y, z), (0.0, 0.0, rng.uniform(0, math.tau)), s)
            placed += 1


def place_set_pieces(pieces: list, registry: dict):
    cache = registry.setdefault("model_templates", {})
    for p in pieces:
        model = p["model"]
        tpl = assets_runtime.model_template(model["asset_id"], model.get("entry"), cache)
        rot = [math.radians(v) for v in p.get("rotation_deg", [0, 0, 0])]
        assets_runtime.instance(tpl, f"Set_{p['id']}", tuple(p.get("position", [0, 0, 0])), tuple(rot), float(p.get("scale", 1.0)))


def create_environment(op: dict, registry: dict | None = None):
    registry = registry if registry is not None else {}
    registry["fog_density"] = float(op.get("fog_density", 0.0))
    if op.get("hdri"):
        setup_hdri_world(op["hdri"], registry)
    preset = op.get("preset", "ancient_forest").lower()
    seed = int(op.get("seed", 42))
    rng = random.Random(seed)
    terrain_var = float(op.get("terrain_variation", 0.4))
    density = float(op.get("vegetation_density", 0.75))
    fast = registry.get("profile") == "fast_cpu"
    if fast:
        density *= 0.45

    ground_col = op.get("ground_color") or (
        [0.36, 0.32, 0.27, 1.0] if "temple" in preset else [0.10, 0.19, 0.09, 1.0]
    )
    foliage_col = op.get("foliage_color") or (
        [0.16, 0.42, 0.17, 1.0] if "vrindavan" in preset else [0.09, 0.26, 0.12, 1.0]
    )

    ground_mat = make_pbr_material("env_ground_mat", ground_col, roughness=0.92)
    bark_mat = make_pbr_material("env_bark_mat", [0.16, 0.11, 0.07, 1.0], roughness=0.9)
    foliage_mat = make_pbr_material("env_foliage_mat", foliage_col, roughness=0.75, subsurface=0.1)
    stone_mat = make_pbr_material("env_stone_mat", [0.22, 0.24, 0.23, 1.0], roughness=0.85)
    flower_mat = make_pbr_material(
        "env_flower_mat",
        [0.95, 0.72, 0.25, 1.0] if "vrindavan" in preset else [0.35, 0.85, 0.78, 1.0],
        roughness=0.4,
        emission_color=[0.45, 0.90, 0.85, 1.0],
        emission_strength=1.4,
    )

    if op.get("scene_model"):
        sm = op["scene_model"]
        path = assets_runtime.resolve(sm["asset_id"], sm.get("entry"))
        _coll, _objs = assets_runtime.import_model(path, f"ENV_{op.get('environment_id', 'main')}")
        if op.get("set_pieces"):
            place_set_pieces(op["set_pieces"], registry)
        if op.get("scatter"):
            scatter_models(op["scatter"], seed, terrain_var, registry)
        return

    # Undulating ground plane (PBR-textured when a texture set is supplied)
    subdiv = 32 if fast else 96
    bpy.ops.mesh.primitive_grid_add(x_subdivisions=subdiv, y_subdivisions=subdiv, size=60.0, location=(0, 6.0, 0.0))
    ground = bpy.context.active_object
    ground.name = "Env_Ground"
    for v in ground.data.vertices:
        wx, wy = v.co.x, v.co.y + 6.0
        v.co.z += _terrain_height(wx, wy, seed, terrain_var)
    bpy.ops.object.shade_smooth()
    if op.get("ground_material"):
        gm = op["ground_material"]
        ground.data.materials.append(pbr_texture_material("env_ground_pbr", gm["asset_id"], float(gm.get("scale", 12.0))))
    else:
        ground.data.materials.append(ground_mat)

    if op.get("set_pieces"):
        place_set_pieces(op["set_pieces"], registry)
    if op.get("scatter"):
        # Real scanned/modelled vegetation & rocks replace procedural stand-ins.
        scatter_models(op["scatter"], seed, terrain_var, registry)
        return

    if "temple" in preset:
        # Stone columns & courtyard tiles
        for idx in range(8):
            angle = idx * (math.pi / 4.0)
            cx = math.cos(angle) * 6.5
            cy = math.sin(angle) * 6.5 + 3.0
            bpy.ops.mesh.primitive_cylinder_add(vertices=12, radius=0.42, depth=5.2, location=(cx, cy, 2.6))
            col = bpy.context.active_object
            col.name = f"Temple_Pillar_{idx}"
            col.data.materials.append(stone_mat)
        return

    # Ancient Forest / Vrindavan trees arranged outside hero sightline corridor
    tree_count = max(12, int(28 * density))
    for i in range(tree_count):
        angle = rng.uniform(0, math.tau)
        radius = rng.uniform(3.8, 22.0)
        tx = math.cos(angle) * radius
        ty = math.sin(angle) * radius + 5.0
        # Keep camera-to-hero center corridor clear (y < 0 and |x| < 2.3)
        if ty < 1.5 and abs(tx) < 2.5:
            tx += 3.2 if tx >= 0 else -3.2

        height = rng.uniform(4.5, 9.5)
        trunk_r = rng.uniform(0.22, 0.46)
        bpy.ops.mesh.primitive_cylinder_add(
            vertices=10,
            radius=trunk_r,
            depth=height,
            location=(tx, ty, height * 0.5 - 0.1),
            rotation=(rng.uniform(-0.05, 0.05), rng.uniform(-0.05, 0.05), rng.uniform(0, math.tau)),
        )
        trunk = bpy.context.active_object
        trunk.name = f"Tree_Trunk_{i}"
        bpy.ops.object.shade_smooth()
        trunk.data.materials.append(bark_mat)

        # Multi-layered stylized canopy
        for c in range(2):
            cr = rng.uniform(1.5, 2.8)
            cz = height - 0.4 + c * 1.1
            bpy.ops.mesh.primitive_ico_sphere_add(
                subdivisions=2,
                radius=cr,
                location=(tx + rng.uniform(-0.5, 0.5), ty + rng.uniform(-0.5, 0.5), cz),
            )
            canopy = bpy.context.active_object
            canopy.name = f"Tree_Canopy_{i}_{c}"
            canopy.scale = (1.1, 1.1, 0.78)
            bpy.ops.object.shade_smooth()
            canopy.data.materials.append(foliage_mat)

    # Mossy boulders & glowing forest flora
    for j in range(7 if fast else 16):
        rx = rng.uniform(-9.0, 9.0)
        ry = rng.uniform(-2.0, 16.0)
        if ry < 1.0 and abs(rx) < 1.6:
            continue
        rr = rng.uniform(0.25, 0.85)
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=rr, location=(rx, ry, rr * 0.4))
        rock = bpy.context.active_object
        rock.name = f"Forest_Rock_{j}"
        rock.scale = (1.3, 1.0, 0.65)
        rock.data.materials.append(stone_mat)

    for k in range(8 if fast else 22):
        fx = rng.uniform(-6.5, 6.5)
        fy = rng.uniform(-1.5, 13.0)
        if abs(fx) < 0.8 and abs(fy) < 0.8:
            continue
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=0.09, location=(fx, fy, 0.14))
        flora = bpy.context.active_object
        flora.name = f"Forest_Flora_{k}"
        flora.data.materials.append(flower_mat)
