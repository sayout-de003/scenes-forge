"""Parameterized VFX generator (magic particles, dust, fog, sparks)."""

import math
import random
import bpy

from character_builder import make_pbr_material


def create_vfx(op: dict, registry: dict):
    effect = op.get("effect_type", "magic_particles").lower()
    intensity = float(op.get("intensity", 1.0))
    f0 = int(op.get("frame_start", 1))
    f1 = max(f0 + 1, int(op.get("frame_end", 24)))
    color = op.get("color") or [0.35, 0.88, 1.0, 1.0]

    center = list(op.get("position") or [0.0, 0.0, 1.3])
    target_cid = op.get("target_character")
    if target_cid and target_cid in registry["characters"]:
        loc = registry["characters"][target_cid].location
        center = [loc.x, loc.y, loc.z + 1.2]

    rng = random.Random(hash((effect, f0, f1)) & 0xFFFFFFFF)

    if "fog" in effect:
        mat = make_pbr_material(
            f"vfx_fog_{f0}",
            color,
            roughness=1.0,
            emission_color=color,
            emission_strength=0.45 * intensity,
        )
        for idx in range(5):
            px = center[0] + rng.uniform(-3.5, 3.5)
            py = center[1] + rng.uniform(-1.5, 3.5)
            pz = 0.5 + idx * 0.25
            bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=1.8, location=(px, py, pz))
            orb = bpy.context.active_object
            orb.name = f"VFX_Mist_{f0}_{idx}"
            orb.scale = (1.6, 1.2, 0.22)
            bpy.ops.object.shade_smooth()
            orb.data.materials.append(mat)
            orb.location = (px, py, pz)
            orb.keyframe_insert(data_path="location", frame=f0)
            orb.location = (px + 0.6, py - 0.3, pz + 0.15)
            orb.keyframe_insert(data_path="location", frame=f1)
        return

    # Glowing particles / dust / sparks: animated emissive orbs swirling upward
    count = max(12, int(24 * intensity))
    em_strength = 6.5 * intensity if ("magic" in effect or "spark" in effect) else 2.5 * intensity
    mat = make_pbr_material(
        f"vfx_{effect}_{f0}",
        color,
        roughness=0.1,
        emission_color=color,
        emission_strength=em_strength,
    )

    for i in range(count):
        base_angle = (i / count) * math.tau
        rad = rng.uniform(0.55, 2.1) if "magic" in effect else rng.uniform(1.0, 4.5)
        z0 = max(0.15, center[2] - 0.7 + rng.uniform(0.0, 1.4))
        size = rng.uniform(0.025, 0.065) if "magic" in effect else rng.uniform(0.015, 0.04)

        p0 = (center[0] + math.cos(base_angle) * rad, center[1] + math.sin(base_angle) * rad, z0)
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=size, location=p0)
        p = bpy.context.active_object
        p.name = f"VFX_Particle_{effect}_{f0}_{i}"
        p.data.materials.append(mat)

        steps = 4
        for s in range(steps + 1):
            t = s / steps
            fr = f0 + int((f1 - f0) * t)
            ang = base_angle + t * (1.8 if "magic" in effect else 0.5)
            r_cur = rad * (1.0 - 0.2 * t if "magic" in effect else 1.0)
            pz = z0 + t * (1.6 if "magic" in effect else 0.7)
            p.location = (
                center[0] + math.cos(ang) * r_cur,
                center[1] + math.sin(ang) * r_cur,
                pz,
            )
            p.keyframe_insert(data_path="location", frame=fr)
