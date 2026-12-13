"""Cinematic lighting & atmospheric world setup."""

import math
import bpy


def _add_light(name: str, ltype: str, location, rotation, energy: float, color=(1.0, 1.0, 1.0), size: float = 2.0):
    ldata = bpy.data.lights.new(name=name, type=ltype)
    ldata.energy = float(energy)
    ldata.color = tuple(color[:3])
    if ltype == "AREA":
        ldata.size = float(size)
    elif ltype == "SUN":
        ldata.angle = math.radians(6.0)
    lobj = bpy.data.objects.new(name=name, object_data=ldata)
    bpy.context.collection.objects.link(lobj)
    lobj.location = location
    lobj.rotation_euler = rotation
    return lobj


def _add_world_volume(density: float, registry: dict | None = None):
    """Physically based atmospheric scattering (god rays through foliage)."""
    world = bpy.context.scene.world
    if registry is not None and registry.get("profile") == "fast_cpu":
        return
    if world is None or density <= 0.0:
        return
    nt = world.node_tree
    out = next((n for n in nt.nodes if n.type == "OUTPUT_WORLD"), None)
    if out is None:
        return
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Density"].default_value = density
    vol.inputs["Anisotropy"].default_value = 0.55
    vol.inputs["Color"].default_value = (0.92, 0.95, 1.0, 1.0)
    nt.links.new(vol.outputs["Volume"], out.inputs["Volume"])


def setup_lighting(op: dict, registry: dict | None = None):
    registry = registry if registry is not None else {}
    preset = op.get("preset", "cinematic_key_fill_rim").lower()
    key_energy = float(op.get("key_energy", 5.0))
    key_color = op.get("key_color")

    if registry.get("hdri_world"):
        # Image-based lighting from the HDRI carries the scene; add a matched
        # sun for crisp shadows plus a soft character key and rim.
        warm = "golden" in preset or "sunset" in preset
        sun_col = key_color or ((1.0, 0.82, 0.6) if warm else (1.0, 0.97, 0.92))
        _add_light("Key_Sun", "SUN", (6, -4, 8), (math.radians(55 if not warm else 72), 0, math.radians(-35)), key_energy * 0.6, sun_col)
        _add_light("Char_Key", "AREA", (2.4, -3.0, 2.6), (math.radians(62), 0, math.radians(-38)), 60.0, (1.0, 0.95, 0.88), size=2.5)
        _add_light("Char_Rim", "AREA", (-0.8, 3.5, 3.0), (math.radians(-58), 0, math.radians(170)), 90.0, sun_col, size=2.0)
        if op.get("volumetric_fog"):
            _add_world_volume(max(0.004, 0.02 * registry.get("fog_density", 0.3)), registry)
        return

    # Configure World background
    world = bpy.context.scene.world
    if world is None:
        world = bpy.data.worlds.new("SceneForgeWorld")
        bpy.context.scene.world = world
    world.use_nodes = True
    nt = world.node_tree
    bg = next((n for n in nt.nodes if n.type == "BACKGROUND"), None)
    if bg is not None:
        if "golden" in preset or "sunset" in preset:
            bg.inputs["Color"].default_value = (0.36, 0.24, 0.14, 1.0)
            bg.inputs["Strength"].default_value = 0.9
        elif "moon" in preset:
            bg.inputs["Color"].default_value = (0.04, 0.08, 0.16, 1.0)
            bg.inputs["Strength"].default_value = 0.65
        else:
            bg.inputs["Color"].default_value = (0.07, 0.13, 0.20, 1.0)
            bg.inputs["Strength"].default_value = 0.85

    if "golden" in preset or "sunset" in preset:
        sun_col = key_color or (1.0, 0.78, 0.45)
        _add_light("Key_Sun", "SUN", (6, -4, 8), (math.radians(68), 0, math.radians(-35)), key_energy * 0.9, sun_col)
        _add_light("Fill_Area", "AREA", (-4.5, -4.0, 2.8), (math.radians(65), 0, math.radians(40)), 65.0, (0.55, 0.75, 1.0), size=4.0)
        _add_light("Rim_Area", "AREA", (1.2, 4.5, 3.6), (math.radians(-55), 0, math.radians(175)), 120.0, (1.0, 0.82, 0.50), size=3.0)
    elif "dramatic_back" in preset:
        _add_light("Rim_Back_Key", "AREA", (0.2, 4.0, 3.2), (math.radians(-62), 0, math.radians(180)), 220.0, (0.45, 0.85, 1.0), size=3.5)
        _add_light("Front_Soft_Fill", "AREA", (-2.2, -3.5, 2.2), (math.radians(70), 0, math.radians(28)), 48.0, (0.95, 0.88, 0.80), size=3.5)
        _add_light("Sky_Top_Accent", "AREA", (0.0, 0.0, 5.0), (0.0, 0.0, 0.0), 85.0, (0.40, 0.82, 1.0), size=3.0)
    else:
        # Volumetric forest / three-point cinematic
        sun_col = key_color or (0.88, 0.94, 1.0)
        _add_light("Key_Sun", "SUN", (5, -3, 10), (math.radians(52), 0, math.radians(-28)), key_energy * 0.7, sun_col)
        _add_light("Hero_Key_Area", "AREA", (2.8, -3.2, 3.0), (math.radians(60), 0, math.radians(-38)), 110.0, (1.0, 0.92, 0.80), size=3.0)
        _add_light("Mystic_Fill", "AREA", (-3.5, -2.8, 2.2), (math.radians(72), 0, math.radians(42)), 55.0, (0.38, 0.72, 0.95), size=4.0)
        _add_light("Forest_Rim", "AREA", (0.0, 5.2, 3.8), (math.radians(-58), 0, math.radians(180)), 140.0, (0.45, 0.92, 0.88), size=4.5)

    if op.get("volumetric_fog"):
        if world.node_tree:
            _add_world_volume(max(0.004, 0.02 * registry.get("fog_density", 0.3)), registry)
