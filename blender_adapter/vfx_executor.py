"""Physically simulated, parameterised VFX library (PRD Section 14).

| effect                              | technique                                                    |
|-------------------------------------|--------------------------------------------------------------|
| fire, smoke, explosion, torch       | Mantaflow gas simulation baked per shot, blackbody volume    |
| magic_particles, sparks, embers     | emissive particle systems + vortex/turbulence fields + bloom |
| rain, snow, dust, fireflies, splash | particle systems with motion blur / refractive droplets      |
| fog, mist, atmosphere               | noise-modulated Principled Volume (true volumetrics)         |
| lightning                           | branching emissive curves with light flashes                 |
| energy_beam, energy_shield          | animated fresnel emission shaders                            |
| destruction                         | fractured rigid bodies driven by an explosive force field    |

Simulation resolution and particle counts scale with the render profile.
Fluid and rigid-body caches are baked by scene_executor before rendering.
"""

import math
import os
import random

import bpy

QUALITY = {
    "fast_cpu": {"res": 24, "count": 0.15, "noise": False},
    "draft": {"res": 32, "count": 0.25, "noise": False},
    "preview": {"res": 56, "count": 0.5, "noise": False},
    "standard": {"res": 96, "count": 1.0, "noise": False},
    "cinematic": {"res": 160, "count": 2.0, "noise": True},
}


def _q(registry):
    return QUALITY.get(registry.get("profile", "preview"), QUALITY["preview"])


def _center(op, registry):
    center = list(op.get("position") or [0.0, 0.0, 1.3])
    cid = op.get("target_character")
    root = registry.get("characters", {}).get(cid) if cid else None
    if root is not None:
        loc = root.matrix_world.translation
        center = [loc.x, loc.y, loc.z + 1.2]
    return center


def _emissive(name, color, strength):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    rgba = tuple(color[:3]) + (1.0,)
    bsdf.inputs["Base Color"].default_value = rgba
    bsdf.inputs["Emission Color"].default_value = rgba
    bsdf.inputs["Emission Strength"].default_value = float(strength)
    return mat


def _fresnel_energy(name, color, strength, alpha_power=2.0):
    """Edge-glowing transparent energy shader with animated noise."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    lw = nt.nodes.new("ShaderNodeLayerWeight")
    lw.inputs["Blend"].default_value = 0.35
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 6.0
    mul = nt.nodes.new("ShaderNodeMath")
    mul.operation = "MULTIPLY"
    pw = nt.nodes.new("ShaderNodeMath")
    pw.operation = "POWER"
    pw.inputs[1].default_value = alpha_power
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Color"].default_value = tuple(color[:3]) + (1.0,)
    em.inputs["Strength"].default_value = strength
    tr = nt.nodes.new("ShaderNodeBsdfTransparent")
    mix = nt.nodes.new("ShaderNodeMixShader")
    nt.links.new(lw.outputs["Facing"], pw.inputs[0])
    nt.links.new(pw.outputs[0], mul.inputs[0])
    nt.links.new(noise.outputs["Fac"], mul.inputs[1])
    nt.links.new(mul.outputs[0], mix.inputs["Fac"])
    nt.links.new(tr.outputs[0], mix.inputs[1])
    nt.links.new(em.outputs[0], mix.inputs[2])
    nt.links.new(mix.outputs[0], out.inputs["Surface"])
    if hasattr(mat, "surface_render_method"):
        mat.surface_render_method = "BLENDED"
    return mat, noise


def _hidden_instance(name, primitive, mat, scale):
    """Particle instance source kept out of frame (instances render, source doesn't)."""
    if primitive == "drop":
        bpy.ops.mesh.primitive_cylinder_add(vertices=6, radius=1.0, depth=1.0, location=(0, 0, -500))
    elif primitive == "flake":
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=1.0, location=(0, 0, -500))
    else:
        bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=1.0, location=(0, 0, -500))
    obj = bpy.context.active_object
    obj.name = name
    obj.scale = scale
    obj.data.materials.append(mat)
    return obj


def _particle_system(emitter, name, *, count, f0, f1, lifetime, instance, size, size_random=0.5,
                     normal=0.0, align=(0.0, 0.0, 0.0), random_vel=0.0, gravity=1.0, brownian=0.0,
                     emit_from="FACE", seed=0):
    mod = emitter.modifiers.new(name, "PARTICLE_SYSTEM")
    psys = mod.particle_system
    psys.seed = seed
    ps = psys.settings
    ps.count = max(1, int(count))
    ps.frame_start = f0
    ps.frame_end = max(f0 + 1, f1)
    ps.lifetime = lifetime
    ps.lifetime_random = 0.4
    ps.emit_from = emit_from
    ps.use_emit_random = True
    ps.normal_factor = normal
    ps.object_align_factor = align
    ps.factor_random = random_vel
    ps.effector_weights.gravity = gravity
    ps.brownian_factor = brownian
    ps.render_type = "OBJECT"
    ps.instance_object = instance
    ps.particle_size = size
    ps.size_random = size_random
    ps.use_rotations = True
    ps.rotation_factor_random = 1.0
    emitter.show_instancer_for_render = False
    return ps


# ---------------------------------------------------------------------------
# Mantaflow gas
# ---------------------------------------------------------------------------

def _fire_volume_material(name, smoke_color, fire: bool):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Density Attribute"].default_value = "density"
    vol.inputs["Density"].default_value = 6.0
    vol.inputs["Color"].default_value = tuple(smoke_color[:3]) + (1.0,)
    if fire:
        vol.inputs["Temperature Attribute"].default_value = "temperature"
        vol.inputs["Blackbody Intensity"].default_value = 1.0
        flame = nt.nodes.new("ShaderNodeAttribute")
        flame.attribute_name = "flame"
        boost = nt.nodes.new("ShaderNodeMath")
        boost.operation = "MULTIPLY"
        boost.inputs[1].default_value = 40.0
        nt.links.new(flame.outputs["Fac"], boost.inputs[0])
        nt.links.new(boost.outputs[0], vol.inputs["Emission Strength"])
        vol.inputs["Emission Color"].default_value = (1.0, 0.45, 0.12, 1.0)
    nt.links.new(vol.outputs["Volume"], out.inputs["Volume"])
    return mat


def _gas(op, registry, kind):
    f0 = int(op["frame_start"])
    f1 = max(f0 + 2, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    explosion = kind == "explosion"
    fire = kind in ("fire", "explosion", "torch", "campfire")
    size = (1.2 if kind == "torch" else 2.2 if kind == "campfire" else 3.0) * max(0.4, k) * (2.0 if explosion else 1.0)
    tag = f"{kind}_{f0}_{len(registry.get('fluid_domains', []))}"

    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(c[0], c[1], c[2] - 0.6 + size * 0.5))
    domain = bpy.context.active_object
    domain.name = f"VFX_Domain_{tag}"
    domain.scale = (size, size, size * (1.8 if not explosion else 1.2))
    mod = domain.modifiers.new("Fluid", "FLUID")
    mod.fluid_type = "DOMAIN"
    ds = mod.domain_settings
    ds.domain_type = "GAS"
    ds.resolution_max = q["res"]
    ds.use_adaptive_domain = True
    ds.use_noise = q["noise"]
    ds.cache_type = "ALL"
    ds.cache_frame_start = f0
    ds.cache_frame_end = f1
    cache_root = registry.get("work_dir") or bpy.app.tempdir
    ds.cache_directory = os.path.join(cache_root, f"fluid_{tag}")
    ds.vorticity = 0.25 if fire else 0.1
    if hasattr(ds, "flame_vorticity"):
        ds.flame_vorticity = 0.6
    ds.use_dissolve_smoke = True
    ds.dissolve_speed = 40 if explosion else 25
    smoke_color = op.get("color") or ([0.12, 0.11, 0.1, 1.0] if fire else [0.7, 0.7, 0.72, 1.0])
    domain.data.materials.append(_fire_volume_material(f"VFX_GasMat_{tag}", smoke_color, fire))

    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=size * (0.12 if not explosion else 0.2),
                                          location=(c[0], c[1], c[2] - 0.6 + size * 0.15))
    flow = bpy.context.active_object
    flow.name = f"VFX_Flow_{tag}"
    flow.hide_render = True
    fm = flow.modifiers.new("Fluid", "FLUID")
    fm.fluid_type = "FLOW"
    fs = fm.flow_settings
    fs.flow_type = "BOTH" if fire else "SMOKE"
    fs.flow_behavior = "INFLOW"
    fs.flow_source = "MESH"
    fs.surface_distance = 1.0
    fs.smoke_color = tuple(smoke_color[:3])
    if fire:
        fs.fuel_amount = 1.6 * k
        fs.temperature = 2.0
    if explosion:
        fs.use_initial_velocity = True
        if hasattr(fs, "velocity_normal"):
            fs.velocity_normal = 6.0
        for fr, fuel in ((f0, 4.0 * k), (f0 + 5, 2.0 * k), (f0 + 8, 0.0)):
            fs.fuel_amount = fuel
            fs.keyframe_insert(data_path="fuel_amount", frame=fr)
            fs.density = 1.0 if fuel > 0 else 0.0
            fs.keyframe_insert(data_path="density", frame=fr)
        light_flash(c, f0, f0 + 10, (1.0, 0.55, 0.2), 4000.0 * k)
        sparks(op, registry, burst=True)

    if fire:
        # fire illuminates its surroundings
        light = bpy.data.lights.new(f"VFX_FireLight_{tag}", "POINT")
        light.color = (1.0, 0.55, 0.22)
        light.energy = 600.0 * k
        light.shadow_soft_size = size * 0.3
        lo = bpy.data.objects.new(light.name, light)
        lo.location = (c[0], c[1], c[2] + size * 0.2)
        bpy.context.collection.objects.link(lo)
        for fr in range(f0, f1 + 1, 3):
            light.energy = 600.0 * k * random.Random(fr).uniform(0.75, 1.15)
            light.keyframe_insert(data_path="energy", frame=fr)

    registry.setdefault("fluid_domains", []).append(domain)


def light_flash(c, f0, f1, color, energy):
    light = bpy.data.lights.new(f"VFX_Flash_{f0}", "POINT")
    light.color = color
    lo = bpy.data.objects.new(light.name, light)
    lo.location = (c[0], c[1], c[2] + 0.5)
    bpy.context.collection.objects.link(lo)
    for fr, e in ((f0 - 1, 0.0), (f0, energy), (f0 + 2, energy * 0.6), (f1, 0.0)):
        light.energy = e
        light.keyframe_insert(data_path="energy", frame=max(1, fr))


# ---------------------------------------------------------------------------
# Particles
# ---------------------------------------------------------------------------

def magic(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    color = op.get("color") or [0.35, 0.88, 1.0, 1.0]
    bpy.ops.mesh.primitive_uv_sphere_add(radius=1.4, location=tuple(c))
    em = bpy.context.active_object
    em.name = f"VFX_MagicEmitter_{f0}"
    inst = _hidden_instance(f"VFX_MagicMote_{f0}", "orb", _emissive(f"VFX_Magic_{f0}", color, 18.0 * k), (1, 1, 1))
    _particle_system(em, "magic", count=600 * k * q["count"], f0=f0, f1=f1, lifetime=40, instance=inst,
                     size=0.018, normal=0.25, random_vel=0.3, gravity=0.0, brownian=0.6, seed=f0)
    bpy.ops.object.effector_add(type="VORTEX", location=tuple(c))
    vortex = bpy.context.active_object
    vortex.field.strength = 1.5 * k
    bpy.ops.object.effector_add(type="TURBULENCE", location=tuple(c))
    turb = bpy.context.active_object
    turb.field.strength = 0.8
    turb.field.size = 0.6
    glow = bpy.data.lights.new(f"VFX_MagicGlow_{f0}", "POINT")
    glow.color = tuple(color[:3])
    glow.energy = 150.0 * k
    gl = bpy.data.objects.new(glow.name, glow)
    gl.location = tuple(c)
    bpy.context.collection.objects.link(gl)


def sparks(op, registry, burst=False):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    color = op.get("color") if (op.get("color") and not burst) else [1.0, 0.55, 0.15, 1.0]
    bpy.ops.mesh.primitive_ico_sphere_add(radius=0.15, location=tuple(c))
    em = bpy.context.active_object
    em.name = f"VFX_SparkEmitter_{f0}_{int(burst)}"
    inst = _hidden_instance(f"VFX_Spark_{f0}_{int(burst)}", "drop", _emissive(f"VFX_SparkMat_{f0}", color, 30.0 * k), (0.12, 0.12, 1.0))
    _particle_system(em, "sparks", count=(500 if burst else 300) * k * q["count"], f0=f0,
                     f1=(f0 + 4) if burst else f1, lifetime=24, instance=inst, size=0.025,
                     normal=6.0 if burst else 2.5, random_vel=1.5, gravity=1.0, seed=f0 + 17)


def embers(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    c = _center(op, registry)
    q = _q(registry)
    bpy.ops.mesh.primitive_plane_add(size=3.0, location=(c[0], c[1], max(0.1, c[2] - 1.0)))
    em = bpy.context.active_object
    em.name = f"VFX_EmberEmitter_{f0}"
    inst = _hidden_instance(f"VFX_Ember_{f0}", "orb", _emissive(f"VFX_EmberMat_{f0}", [1.0, 0.4, 0.08], 25.0), (1, 1, 1))
    _particle_system(em, "embers", count=250 * q["count"], f0=f0, f1=f1, lifetime=70, instance=inst,
                     size=0.012, normal=0.8, random_vel=0.3, gravity=-0.05, brownian=0.8, seed=f0 + 3)


def rain(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    q = _q(registry)
    bpy.ops.mesh.primitive_plane_add(size=40.0, location=(0.0, 6.0, 14.0))
    em = bpy.context.active_object
    em.name = f"VFX_RainEmitter_{f0}"
    drop = bpy.data.materials.new(f"VFX_RainMat_{f0}")
    drop.use_nodes = True
    b = next(n for n in drop.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Transmission Weight"].default_value = 1.0
    b.inputs["Roughness"].default_value = 0.05
    b.inputs["IOR"].default_value = 1.33
    inst = _hidden_instance(f"VFX_Drop_{f0}", "drop", drop, (0.12, 0.12, 2.5))
    # pre-roll so rain is already falling on the first frame
    _particle_system(em, "rain", count=12000 * k * q["count"], f0=f0 - 40, f1=f1, lifetime=40, instance=inst,
                     size=0.03, align=(0.0, 0.0, -14.0), random_vel=0.2, gravity=1.0, seed=f0 + 5)


def snow(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    q = _q(registry)
    bpy.ops.mesh.primitive_plane_add(size=40.0, location=(0.0, 6.0, 10.0))
    em = bpy.context.active_object
    em.name = f"VFX_SnowEmitter_{f0}"
    flake = bpy.data.materials.new(f"VFX_SnowMat_{f0}")
    flake.use_nodes = True
    b = next(n for n in flake.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Base Color"].default_value = (0.95, 0.97, 1.0, 1.0)
    b.inputs["Subsurface Weight"].default_value = 0.4
    inst = _hidden_instance(f"VFX_Flake_{f0}", "flake", flake, (1.0, 1.0, 0.3))
    _particle_system(em, "snow", count=5000 * k * q["count"], f0=f0 - 200, f1=f1, lifetime=260, instance=inst,
                     size=0.012, align=(0.0, 0.0, -1.0), random_vel=0.2, gravity=0.02, brownian=0.5, seed=f0 + 9)


def motes(op, registry, fireflies=False):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(c[0], c[1] + 2.0, 1.6))
    em = bpy.context.active_object
    em.name = f"VFX_MoteVolume_{f0}_{int(fireflies)}"
    em.scale = (8.0, 8.0, 3.0)
    color = op.get("color") or ([1.0, 0.85, 0.35, 1.0] if fireflies else [0.95, 0.9, 0.8, 1.0])
    mat = _emissive(f"VFX_MoteMat_{f0}", color, 12.0 * k if fireflies else 0.6)
    inst = _hidden_instance(f"VFX_Mote_{f0}_{int(fireflies)}", "orb", mat, (1, 1, 1))
    _particle_system(em, "motes", count=(150 if fireflies else 1500) * k * q["count"], f0=f0 - 100, f1=f1,
                     lifetime=400, instance=inst, size=0.02 if fireflies else 0.004, gravity=0.0,
                     brownian=0.25 if fireflies else 0.08, emit_from="VOLUME", seed=f0 + 11)


def splash(op, registry):
    f0 = int(op["frame_start"])
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    bpy.ops.mesh.primitive_circle_add(radius=0.4, fill_type="NGON", location=(c[0], c[1], max(0.02, c[2] - 1.2)))
    em = bpy.context.active_object
    em.name = f"VFX_SplashEmitter_{f0}"
    water = bpy.data.materials.new(f"VFX_Water_{f0}")
    water.use_nodes = True
    b = next(n for n in water.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    b.inputs["Transmission Weight"].default_value = 1.0
    b.inputs["Roughness"].default_value = 0.02
    b.inputs["IOR"].default_value = 1.33
    inst = _hidden_instance(f"VFX_Droplet_{f0}", "orb", water, (1, 1, 1))
    _particle_system(em, "splash", count=900 * k * q["count"], f0=f0, f1=f0 + 4, lifetime=40, instance=inst,
                     size=0.02, normal=4.5 * k, random_vel=1.2, gravity=1.0, seed=f0 + 13)


# ---------------------------------------------------------------------------
# Volumes, lightning, energy, destruction
# ---------------------------------------------------------------------------

def fog(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    color = op.get("color") or [0.85, 0.9, 0.95, 1.0]
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=(c[0], c[1] + 4.0, 1.2))
    box = bpy.context.active_object
    box.name = f"VFX_FogVolume_{f0}"
    box.scale = (30.0, 30.0, 2.6)
    mat = bpy.data.materials.new(f"VFX_FogMat_{f0}")
    mat.use_nodes = True
    nt = mat.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 1.6
    noise.inputs["Detail"].default_value = 6.0
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    ramp.color_ramp.elements[0].position = 0.42
    ramp.color_ramp.elements[1].position = 0.75
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    inv = nt.nodes.new("ShaderNodeMath")
    inv.operation = "SUBTRACT"
    inv.inputs[0].default_value = 1.0
    mul = nt.nodes.new("ShaderNodeMath")
    mul.operation = "MULTIPLY"
    dens = nt.nodes.new("ShaderNodeMath")
    dens.operation = "MULTIPLY"
    dens.inputs[1].default_value = 0.35 * k
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Color"].default_value = tuple(color[:3]) + (1.0,)
    vol.inputs["Anisotropy"].default_value = 0.4
    nt.links.new(coord.outputs["Object"], mapping.inputs["Vector"])
    nt.links.new(mapping.outputs["Vector"], noise.inputs["Vector"])
    nt.links.new(noise.outputs["Fac"], ramp.inputs["Fac"])
    # fade density with height (ground-hugging mist)
    nt.links.new(coord.outputs["Generated"], sep.inputs["Vector"])
    nt.links.new(sep.outputs["Z"], inv.inputs[1])
    nt.links.new(ramp.outputs["Color"], mul.inputs[0])
    nt.links.new(inv.outputs[0], mul.inputs[1])
    nt.links.new(mul.outputs[0], dens.inputs[0])
    nt.links.new(dens.outputs[0], vol.inputs["Density"])
    nt.links.new(vol.outputs["Volume"], out.inputs["Volume"])
    box.data.materials.append(mat)
    # drift
    mapping.inputs["Location"].default_value = (0.0, 0.0, 0.0)
    mapping.inputs["Location"].keyframe_insert("default_value", frame=f0)
    mapping.inputs["Location"].default_value = (0.25, -0.12, 0.03)
    mapping.inputs["Location"].keyframe_insert("default_value", frame=f1)


def lightning(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    color = op.get("color") or [0.75, 0.85, 1.0, 1.0]
    rng = random.Random(f0 * 31)
    mat = _emissive(f"VFX_BoltMat_{f0}", color, 80.0 * k)
    strikes = sorted({f0 + int(rng.uniform(0, max(1, f1 - f0 - 4))) for _ in range(max(1, int(2 * k)))})
    for si, sf in enumerate(strikes):
        curve = bpy.data.curves.new(f"VFX_Bolt_{f0}_{si}", "CURVE")
        curve.dimensions = "3D"
        curve.bevel_depth = 0.025
        top = (c[0] + rng.uniform(-3, 3), c[1] + rng.uniform(4, 10), 18.0)

        def branch(start, length, depth):
            spline = curve.splines.new("POLY")
            pts = [start]
            x, y, z = start
            steps = 12 if depth == 0 else 5
            for _ in range(steps):
                x += rng.uniform(-0.6, 0.6)
                y += rng.uniform(-0.3, 0.3)
                z -= length / steps
                pts.append((x, y, max(0.0, z)))
            spline.points.add(len(pts) - 1)
            for i, p in enumerate(pts):
                spline.points[i].co = (p[0], p[1], p[2], 1.0)
            if depth < 2:
                for p in pts[2:-2:3]:
                    if rng.random() < 0.5:
                        branch(p, length * 0.35, depth + 1)

        branch(top, 18.0, 0)
        bolt = bpy.data.objects.new(curve.name, curve)
        bolt.data.materials.append(mat)
        bpy.context.collection.objects.link(bolt)
        for fr, vis in ((sf - 1, True), (sf, False), (sf + 2, True), (sf + 3, False), (sf + 4, True)):
            bolt.hide_render = vis
            bolt.keyframe_insert(data_path="hide_render", frame=max(1, fr))
        light_flash((top[0], top[1], 12.0), sf, sf + 4, tuple(color[:3]), 50000.0 * k)


def energy_beam(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    color = op.get("color") or [0.4, 0.8, 1.0, 1.0]
    bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.12 * k, depth=12.0,
                                        location=(c[0], c[1] + 6.0, c[2]), rotation=(math.radians(90), 0, 0))
    beam = bpy.context.active_object
    beam.name = f"VFX_Beam_{f0}"
    mat, noise = _fresnel_energy(f"VFX_BeamMat_{f0}", color, 40.0 * k, alpha_power=0.6)
    beam.data.materials.append(mat)
    for fr, sc in ((f0, 0.0), (f0 + 4, 1.0), (f1 - 4, 1.0), (f1, 0.0)):
        beam.scale = (max(0.001, sc), max(0.001, sc), 1.0)
        beam.keyframe_insert(data_path="scale", frame=max(f0, fr))
    glow = bpy.data.lights.new(f"VFX_BeamLight_{f0}", "POINT")
    glow.color = tuple(color[:3])
    glow.energy = 800.0 * k
    gl = bpy.data.objects.new(glow.name, glow)
    gl.location = tuple(c)
    bpy.context.collection.objects.link(gl)


def energy_shield(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    color = op.get("color") or [0.35, 0.75, 1.0, 1.0]
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, radius=1.4, location=(c[0], c[1], c[2] - 0.3))
    sh = bpy.context.active_object
    sh.name = f"VFX_Shield_{f0}"
    bpy.ops.object.shade_smooth()
    mat, noise = _fresnel_energy(f"VFX_ShieldMat_{f0}", color, 12.0 * k)
    sh.data.materials.append(mat)
    for fr in range(f0, f1 + 1, 6):
        noise.inputs["Scale"].default_value = 6.0 + 1.5 * math.sin(fr * 0.4)
        noise.inputs["Scale"].keyframe_insert("default_value", frame=fr)
    for fr, sc in ((f0, 0.01), (f0 + 6, 1.05), (f0 + 9, 1.0)):
        sh.scale = (sc, sc, sc)
        sh.keyframe_insert(data_path="scale", frame=fr)


def destruction(op, registry):
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    q = _q(registry)
    scene = bpy.context.scene
    if scene.rigidbody_world is None:
        bpy.ops.rigidbody.world_add()
    rbw = scene.rigidbody_world
    rbw.point_cache.frame_start = f0
    rbw.point_cache.frame_end = f1
    n = 2 if q["count"] < 0.2 else 3 if q["count"] < 1.0 else 5
    stone = bpy.data.materials.new(f"VFX_Rubble_{f0}")
    stone.use_nodes = True
    next(x for x in stone.node_tree.nodes if x.type == "BSDF_PRINCIPLED").inputs["Base Color"].default_value = (0.42, 0.4, 0.37, 1.0)
    rng = random.Random(f0)
    size = 1.6 * k
    step = size / n
    for ix in range(n):
        for iy in range(n):
            for iz in range(n):
                loc = (c[0] - size / 2 + (ix + 0.5) * step, c[1] + 2.0 - size / 2 + (iy + 0.5) * step,
                       (iz + 0.5) * step)
                bpy.ops.mesh.primitive_cube_add(size=step * 0.96, location=loc,
                                                rotation=(rng.uniform(-.05, .05), rng.uniform(-.05, .05), 0))
                chunk = bpy.context.active_object
                chunk.name = f"VFX_Chunk_{f0}_{ix}{iy}{iz}"
                chunk.data.materials.append(stone)
                bpy.ops.rigidbody.object_add(type="ACTIVE")
                chunk.rigid_body.mass = 2.0
                chunk.rigid_body.friction = 0.7
    bpy.ops.object.effector_add(type="FORCE", location=(c[0], c[1] + 2.0, size * 0.3))
    blast = bpy.context.active_object
    blast.name = f"VFX_Blast_{f0}"
    for fr, s in ((f0, 0.0), (f0 + 1, -900.0 * k), (f0 + 4, 0.0)):
        blast.field.strength = s
        blast.field.keyframe_insert(data_path="strength", frame=fr)
    if not any(o.rigid_body and o.rigid_body.type == "PASSIVE" for o in scene.objects if o.rigid_body):
        ground = bpy.data.objects.get("Env_Ground")
        if ground is not None:
            bpy.context.view_layer.objects.active = ground
            ground.select_set(True)
            bpy.ops.rigidbody.object_add(type="PASSIVE")
    registry["has_rigidbody"] = True


# ---------------------------------------------------------------------------
# Dispatch
# ---------------------------------------------------------------------------

def _cheap_fire(op, registry, kind):
    """Simulation-free fire/smoke for the fast CPU profile: emissive embers,
    sparks for explosions, and a flickering fire light."""
    f0, f1 = int(op["frame_start"]), max(int(op["frame_start"]) + 1, int(op["frame_end"]))
    k = float(op.get("intensity", 1.0))
    c = _center(op, registry)
    if kind != "smoke":
        embers(op, registry)
        light = bpy.data.lights.new(f"VFX_CheapFireLight_{f0}", "POINT")
        light.color = (1.0, 0.55, 0.22)
        lo = bpy.data.objects.new(light.name, light)
        lo.location = (c[0], c[1], c[2])
        bpy.context.collection.objects.link(lo)
        for fr in range(f0, f1 + 1, 4):
            light.energy = 500.0 * k * random.Random(fr).uniform(0.7, 1.2)
            light.keyframe_insert(data_path="energy", frame=fr)
    if kind == "explosion":
        sparks(op, registry, burst=True)
        light_flash(c, f0, f0 + 8, (1.0, 0.55, 0.2), 3000.0 * k)
    if kind == "smoke":
        motes(op, registry, fireflies=False)


def create_vfx(op: dict, registry: dict):
    e = op.get("effect_type", "magic_particles").lower()
    fast = registry.get("profile") == "fast_cpu"
    if fast and any(t in e for t in ("explosion", "campfire", "torch", "fire", "flame", "smoke")):
        kind = "explosion" if "explosion" in e else "smoke" if "smoke" in e else "fire"
        _cheap_fire(op, registry, kind)
        return
    if fast and any(t in e for t in ("fog", "mist", "atmos", "god_ray")):
        return  # volumetrics are the slowest thing on CPU; skipped in fast_cpu
    if "explosion" in e:
        _gas(op, registry, "explosion")
    elif "campfire" in e:
        _gas(op, registry, "campfire")
    elif "torch" in e:
        _gas(op, registry, "torch")
    elif "fire" in e or "flame" in e:
        _gas(op, registry, "fire")
    elif "smoke" in e:
        _gas(op, registry, "smoke")
    elif "ember" in e:
        embers(op, registry)
    elif "spark" in e:
        sparks(op, registry)
    elif "rain" in e:
        rain(op, registry)
    elif "snow" in e:
        snow(op, registry)
    elif "firefl" in e:
        motes(op, registry, fireflies=True)
    elif "dust" in e:
        motes(op, registry, fireflies=False)
    elif "splash" in e or "water" in e:
        splash(op, registry)
    elif "fog" in e or "mist" in e or "atmos" in e or "god_ray" in e:
        fog(op, registry)
    elif "lightning" in e or "thunder" in e:
        lightning(op, registry)
    elif "beam" in e or "laser" in e:
        energy_beam(op, registry)
    elif "shield" in e or "barrier" in e:
        energy_shield(op, registry)
    elif "destruct" in e or "collapse" in e or "debris" in e:
        destruction(op, registry)
    else:
        magic(op, registry)


def bake_simulations(registry: dict):
    """Bake fluid domains and rigid-body/particle caches before rendering."""
    for domain in registry.get("fluid_domains", []):
        for o in bpy.context.selected_objects:
            o.select_set(False)
        domain.select_set(True)
        bpy.context.view_layer.objects.active = domain
        with bpy.context.temp_override(active_object=domain, object=domain, selected_objects=[domain]):
            bpy.ops.fluid.bake_all()
        print(f"[sceneforge] baked fluid domain {domain.name}")
    if registry.get("has_rigidbody"):
        try:
            with bpy.context.temp_override(scene=bpy.context.scene):
                bpy.ops.ptcache.bake_all(bake=True)
        except Exception as exc:
            print(f"[sceneforge] rigid body bake skipped (will simulate on the fly): {exc}")
