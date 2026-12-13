"""Resolve and import asset bundles that the worker downloaded and verified.

The worker passes `config["assets"] = {asset_id: {"dir", "entry", "roles"}}`.
Only files inside those verified bundle directories can be loaded.
"""

import os

import bpy

_CONFIG = {"assets": {}}

MODEL_EXT = (".glb", ".gltf", ".fbx", ".blend", ".obj", ".usd", ".usdz", ".usdc")


def configure(config: dict):
    _CONFIG["assets"] = config.get("assets") or {}


def _bundle(asset_id: str) -> dict:
    b = _CONFIG["assets"].get(asset_id)
    if not b:
        raise RuntimeError(f"asset bundle '{asset_id}' was not provided to this worker job")
    return b


def resolve(asset_id: str, entry: str | None = None, role: str | None = None) -> str:
    """Absolute path of a file inside a verified bundle."""
    b = _bundle(asset_id)
    root = os.path.realpath(b["dir"])
    rel = entry or (b.get("roles") or {}).get(role or "") or b.get("entry")
    if not rel:
        # first model file in the bundle
        for dirpath, _, files in os.walk(root):
            for f in sorted(files):
                if f.lower().endswith(MODEL_EXT):
                    rel = os.path.relpath(os.path.join(dirpath, f), root)
                    break
            if rel:
                break
    if not rel:
        raise RuntimeError(f"asset '{asset_id}': cannot determine entry file")
    path = os.path.realpath(os.path.join(root, rel))
    if not path.startswith(root + os.sep):
        raise RuntimeError(f"asset '{asset_id}': path escapes bundle: {rel}")
    if not os.path.exists(path):
        raise RuntimeError(f"asset '{asset_id}': missing file {rel}")
    return path


def roles(asset_id: str) -> dict:
    b = _bundle(asset_id)
    root = os.path.realpath(b["dir"])
    out = {}
    for role, rel in (b.get("roles") or {}).items():
        p = os.path.realpath(os.path.join(root, rel))
        if p.startswith(root + os.sep) and os.path.exists(p):
            out[role] = p
    return out


def import_model(path: str, collection_name: str):
    """Import a model file into a fresh collection; returns (collection, objects)."""
    before = set(bpy.data.objects)
    low = path.lower()
    coll = bpy.data.collections.new(collection_name)
    bpy.context.scene.collection.children.link(coll)
    layer_coll = bpy.context.view_layer.layer_collection.children[coll.name]
    prev_active = bpy.context.view_layer.active_layer_collection
    bpy.context.view_layer.active_layer_collection = layer_coll
    try:
        if low.endswith((".glb", ".gltf")):
            bpy.ops.import_scene.gltf(filepath=path)
        elif low.endswith(".fbx"):
            bpy.ops.import_scene.fbx(filepath=path, automatic_bone_orientation=True)
        elif low.endswith(".obj"):
            bpy.ops.wm.obj_import(filepath=path)
        elif low.endswith((".usd", ".usdz", ".usdc")):
            bpy.ops.wm.usd_import(filepath=path)
        elif low.endswith(".blend"):
            with bpy.data.libraries.load(path, link=False) as (src, dst):
                dst.objects = list(src.objects)
            for obj in dst.objects:
                if obj is not None:
                    coll.objects.link(obj)
        else:
            raise RuntimeError(f"unsupported model format: {path}")
    finally:
        bpy.context.view_layer.active_layer_collection = prev_active

    new_objs = [o for o in bpy.data.objects if o not in before]
    for o in new_objs:
        if o.name not in coll.objects:
            for c in list(o.users_collection):
                c.objects.unlink(o)
            coll.objects.link(o)
    return coll, new_objs


def world_bbox(objects):
    """Axis-aligned world bounding box (min, max) of mesh objects."""
    from mathutils import Vector

    lo = Vector((1e9, 1e9, 1e9))
    hi = Vector((-1e9, -1e9, -1e9))
    found = False
    bpy.context.view_layer.update()
    for o in objects:
        if o.type != "MESH":
            continue
        for corner in o.bound_box:
            w = o.matrix_world @ Vector(corner)
            lo = Vector((min(lo.x, w.x), min(lo.y, w.y), min(lo.z, w.z)))
            hi = Vector((max(hi.x, w.x), max(hi.y, w.y), max(hi.z, w.z)))
            found = True
    return (lo, hi) if found else (None, None)


def model_template(asset_id: str, entry: str | None, cache: dict):
    """Import a model once into a hidden template collection for instancing."""
    key = (asset_id, entry)
    if key in cache:
        return cache[key]
    path = resolve(asset_id, entry)
    coll, objs = import_model(path, f"TPL_{asset_id}")
    # Move root objects to origin so instances place cleanly.
    roots = [o for o in objs if o.parent is None]
    lo, hi = world_bbox(objs)
    if lo is not None:
        cx, cy = (lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0
        for r in roots:
            r.location.x -= cx
            r.location.y -= cy
            r.location.z -= lo.z
    # Exclude template from render; instances reference it.
    layer_coll = bpy.context.view_layer.layer_collection.children.get(coll.name)
    if layer_coll is not None:
        layer_coll.exclude = True
    cache[key] = coll
    return coll


def instance(coll, name: str, location, rotation, scale: float):
    empty = bpy.data.objects.new(name, None)
    empty.instance_type = "COLLECTION"
    empty.instance_collection = coll
    empty.location = location
    empty.rotation_euler = rotation
    empty.scale = (scale, scale, scale)
    bpy.context.scene.collection.objects.link(empty)
    return empty
