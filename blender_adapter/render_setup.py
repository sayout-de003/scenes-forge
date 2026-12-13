"""Physically based render configuration per quality profile.

| profile   | engine                       | samples | extras                                   |
|-----------|------------------------------|---------|------------------------------------------|
| draft     | Eevee (GPU) / Cycles CPU     | 16      | fast blocking                            |
| preview   | Eevee raytraced / Cycles     | 64      | denoise                                  |
| standard  | Cycles path tracing          | 256     | adaptive, OIDN, motion blur, volumetrics |
| cinematic | Cycles path tracing          | 1024    | adaptive 0.005, 16 bounces, mblur, bloom |
| fast_cpu  | Cycles (CPU or GPU)          | 8       | <=480p, every 2nd frame, 2 bounces, OIDN, |
|           |                              |         | simplify, persistent data, no volumes    |

GPU devices (OptiX/CUDA/HIP/Metal/oneAPI) are detected and enabled
automatically unless the worker runs with --cpu-only.
"""

import bpy

PROFILE = {
    "draft": {"cycles": False, "bounces": 4, "adaptive": 0.1, "mblur": False, "bloom": 0.25},
    "preview": {"cycles": False, "bounces": 6, "adaptive": 0.05, "mblur": False, "bloom": 0.35},
    "standard": {"cycles": True, "bounces": 8, "adaptive": 0.01, "mblur": True, "bloom": 0.45},
    "cinematic": {"cycles": True, "bounces": 16, "adaptive": 0.005, "mblur": True, "bloom": 0.5},
    "fast_cpu": {"cycles": True, "bounces": 2, "adaptive": 0.1, "mblur": False, "bloom": 0.0},
}


def _configure_fast_cpu(scene, samples: int, gpu: str):
    """~2 s/frame on a 4-8 core CPU at 480p for typical SceneForge shots."""
    scene.render.engine = "CYCLES"
    cy = scene.cycles
    cy.device = "GPU" if gpu != "CPU" else "CPU"
    cy.samples = max(4, min(int(samples), 12))
    cy.use_adaptive_sampling = False
    cy.use_denoising = True
    for attr, val in (
        ("denoiser", "OPENIMAGEDENOISE"),
        ("denoising_prefilter", "FAST"),
        ("denoising_input_passes", "RGB_ALBEDO"),
        ("max_bounces", 2),
        ("diffuse_bounces", 1),
        ("glossy_bounces", 1),
        ("transmission_bounces", 2),
        ("volume_bounces", 0),
        ("transparent_max_bounces", 4),
        ("caustics_reflective", False),
        ("caustics_refractive", False),
        ("blur_glossy", 2.0),
        ("sample_clamp_indirect", 3.0),
        ("use_light_tree", True),
        ("light_sampling_threshold", 0.05),
        ("use_auto_tile", False),
        ("volume_step_rate", 4.0),
        ("volume_max_steps", 64),
    ):
        try:
            if hasattr(cy, attr):
                setattr(cy, attr, val)
        except Exception:
            pass
    # Fewer pixel filter samples & no texture-heavy work.
    r = scene.render
    r.use_simplify = True
    for attr, val in (
        ("simplify_subdivision_render", 0),
        ("simplify_child_particles_render", 0.25),
        ("simplify_volumes", 0.25),
    ):
        if hasattr(r, attr):
            setattr(r, attr, val)
    if hasattr(cy, "texture_limit_render"):
        try:
            cy.texture_limit_render = "1024"
        except Exception:
            pass
    if hasattr(r, "filter_size"):
        r.filter_size = 1.5
    # Hide pure-decoration lights and volumes that cost CPU without reading at 480p.
    for obj in scene.objects:
        if obj.type == "MESH" and obj.name.startswith("VFX_FogVolume"):
            obj.hide_render = True


def enable_gpu() -> str:
    """Enable the best available GPU backend for Cycles; returns its name or 'CPU'."""
    try:
        prefs = bpy.context.preferences.addons["cycles"].preferences
    except Exception:
        return "CPU"
    for backend in ("OPTIX", "CUDA", "HIP", "METAL", "ONEAPI"):
        try:
            prefs.compute_device_type = backend
        except Exception:
            continue
        try:
            prefs.get_devices()
        except Exception:
            pass
        gpus = [d for d in prefs.devices if d.type != "CPU"]
        if gpus:
            for d in prefs.devices:
                d.use = d.type != "CPU"
            return backend
    return "CPU"


def configure(scene, profile: str, samples: int, cpu_only: bool, dimension: str):
    p = PROFILE.get(profile, PROFILE["preview"])
    gpu = "CPU" if cpu_only else enable_gpu()
    use_cycles = p["cycles"] or gpu == "CPU"  # Eevee needs a GPU context
    if dimension == "mode2d":
        use_cycles = False if gpu != "CPU" else True

    # Keep BVH/scene data between frames: big win for frame-by-frame rendering.
    if hasattr(scene.render, "use_persistent_data"):
        scene.render.use_persistent_data = True

    if profile == "fast_cpu" and dimension != "mode2d":
        _configure_fast_cpu(scene, samples, gpu)
    elif use_cycles:
        scene.render.engine = "CYCLES"
        cy = scene.cycles
        cy.device = "GPU" if gpu != "CPU" else "CPU"
        cy.samples = int(samples)
        cy.use_adaptive_sampling = True
        cy.adaptive_threshold = p["adaptive"]
        cy.use_denoising = True
        try:
            cy.denoiser = "OPTIX" if gpu == "OPTIX" else "OPENIMAGEDENOISE"
        except Exception:
            pass
        cy.max_bounces = p["bounces"]
        for attr, val in (
            ("diffuse_bounces", min(4, p["bounces"])),
            ("glossy_bounces", min(6, p["bounces"])),
            ("transmission_bounces", p["bounces"]),
            ("volume_bounces", 2 if profile in ("standard", "cinematic") else 0),
            ("transparent_max_bounces", max(8, p["bounces"])),
            ("caustics_reflective", False),
            ("caustics_refractive", False),
            ("use_light_tree", True),
            ("volume_step_rate", 1.0 if profile == "cinematic" else 2.0),
        ):
            if hasattr(cy, attr):
                setattr(cy, attr, val)
        if gpu == "CPU" and profile in ("draft", "preview"):
            # Keep CPU-only servers responsive: cap samples & bounces.
            cy.samples = min(cy.samples, 32 if profile == "draft" else 96)
            cy.max_bounces = min(cy.max_bounces, 4)
    else:
        scene.render.engine = "BLENDER_EEVEE"
        ee = scene.eevee
        if hasattr(ee, "taa_render_samples"):
            ee.taa_render_samples = int(samples)
        if hasattr(ee, "use_raytracing"):
            ee.use_raytracing = profile != "draft"
        if hasattr(ee, "use_shadows"):
            ee.use_shadows = True
        if hasattr(ee, "use_volumetric_shadows"):
            ee.use_volumetric_shadows = profile != "draft"
        if hasattr(ee, "volumetric_end"):
            ee.volumetric_end = 80.0

    scene.render.use_motion_blur = bool(p["mblur"])
    if hasattr(scene.render, "motion_blur_shutter"):
        scene.render.motion_blur_shutter = 0.5
    scene.render.film_transparent = False
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGB"
    scene.render.image_settings.color_depth = "16" if profile == "cinematic" else "8"
    if profile == "fast_cpu":
        # fastest PNG write
        scene.render.image_settings.compression = 15

    if dimension != "mode2d":
        try:
            scene.view_settings.view_transform = "AgX"
            scene.view_settings.look = "AgX - Medium High Contrast" if profile in ("standard", "cinematic") else "AgX - Base Contrast"
        except Exception:
            pass
    return {"engine": scene.render.engine, "device": gpu}


def setup_compositor(scene, profile: str):
    """Bloom (glare), subtle lens dispersion; supports Blender 5.x node groups and 4.x scene trees."""
    p = PROFILE.get(profile, PROFILE["preview"])
    if profile == "fast_cpu":
        scene.render.use_compositing = False
        return
    try:
        if hasattr(scene, "compositing_node_group"):
            tree = bpy.data.node_groups.new("SF_Compositor", "CompositorNodeTree")
            scene.compositing_node_group = tree
            tree.interface.new_socket(name="Image", in_out="OUTPUT", socket_type="NodeSocketColor")
            rl = tree.nodes.new("CompositorNodeRLayers")
            glare = tree.nodes.new("CompositorNodeGlare")
            glare.inputs["Type"].default_value = "Bloom"
            if "Threshold" in glare.inputs:
                glare.inputs["Threshold"].default_value = 1.0
            if "Strength" in glare.inputs:
                glare.inputs["Strength"].default_value = p["bloom"]
            if "Quality" in glare.inputs:
                glare.inputs["Quality"].default_value = "High" if profile == "cinematic" else "Medium"
            lens = tree.nodes.new("CompositorNodeLensdist")
            if "Dispersion" in lens.inputs:
                lens.inputs["Dispersion"].default_value = 0.012 if profile in ("standard", "cinematic") else 0.0
            out = tree.nodes.new("NodeGroupOutput")
            tree.links.new(rl.outputs["Image"], glare.inputs["Image"])
            tree.links.new(glare.outputs["Image"], lens.inputs["Image"])
            tree.links.new(lens.outputs["Image"], out.inputs[0])
        else:
            scene.use_nodes = True
            tree = scene.node_tree
            for n in list(tree.nodes):
                tree.nodes.remove(n)
            rl = tree.nodes.new("CompositorNodeRLayers")
            glare = tree.nodes.new("CompositorNodeGlare")
            if hasattr(glare, "glare_type"):
                glare.glare_type = "BLOOM" if "BLOOM" in [i.identifier for i in glare.bl_rna.properties["glare_type"].enum_items] else "FOG_GLOW"
            if hasattr(glare, "threshold"):
                glare.threshold = 1.0
            comp = tree.nodes.new("CompositorNodeComposite")
            tree.links.new(rl.outputs["Image"], glare.inputs["Image"])
            tree.links.new(glare.outputs["Image"], comp.inputs["Image"])
        scene.render.use_compositing = True
    except Exception as exc:  # compositor polish must never break a render
        print(f"[sceneforge] compositor setup skipped: {exc}")
