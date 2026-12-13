"""Deterministic procedural environment builder for Blender 4.x / 5.x."""

import math
import random
import bpy

from character_builder import make_pbr_material


def create_environment(op: dict):
    preset = op.get("preset", "ancient_forest").lower()
    seed = int(op.get("seed", 42))
    rng = random.Random(seed)
    terrain_var = float(op.get("terrain_variation", 0.4))
    density = float(op.get("vegetation_density", 0.75))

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

    # Undulating forest ground plane
    bpy.ops.mesh.primitive_grid_add(x_subdivisions=36, y_subdivisions=36, size=60.0, location=(0, 6.0, 0.0))
    ground = bpy.context.active_object
    ground.name = "Env_Ground"
    for v in ground.data.vertices:
        dist = math.hypot(v.co.x, v.co.y - 6.0)
        if dist > 2.2:
            v.co.z += terrain_var * 0.45 * math.sin(v.co.x * 0.4 + seed) * math.cos(v.co.y * 0.35)
    bpy.ops.object.shade_smooth()
    ground.data.materials.append(ground_mat)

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
    for j in range(16):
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

    for k in range(22):
        fx = rng.uniform(-6.5, 6.5)
        fy = rng.uniform(-1.5, 13.0)
        if abs(fx) < 0.8 and abs(fy) < 0.8:
            continue
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=0.09, location=(fx, fy, 0.14))
        flora = bpy.context.active_object
        flora.name = f"Forest_Flora_{k}"
        flora.data.materials.append(flower_mat)
