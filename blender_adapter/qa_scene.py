"""Geometric shot QA measured inside Blender (PRD Section 18).

For sampled frames, checks every character against the active camera:
  * OUT_OF_FRAME / PARTIALLY_OUT_OF_FRAME  - projected bbox vs. frame bounds
  * SUBJECT_TOO_SMALL                     - projected height < 8% of frame
  * SUBJECT_OCCLUDED                      - ray from camera to head hits other geometry
  * CHARACTER_BELOW_GROUND                - feet below terrain
  * CAMERA_INSIDE_GEOMETRY                - camera origin enclosed by a mesh
Results are written as JSON for the worker to upload; the server turns them
into QA findings with suggested corrective operations.
"""

import json

import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector


def _character_points(root):
    pts = []
    objs = [root] + list(root.children_recursive)
    for o in objs:
        if o.type == "MESH" and not o.hide_render:
            for c in o.bound_box:
                pts.append(o.matrix_world @ Vector(c))
    if not pts:
        pts = [root.matrix_world.translation, root.matrix_world.translation + Vector((0, 0, 1.7))]
    return pts, objs


def _sample_frames(scene, n=5):
    f0, f1 = scene.frame_start, scene.frame_end
    if f1 <= f0:
        return [f0]
    return sorted({int(f0 + (f1 - f0) * i / (n - 1)) for i in range(n)})


def run_qa(registry: dict, report_path: str | None, shot_id: str = ""):
    scene = bpy.context.scene
    cam = scene.camera
    findings = []
    if cam is None:
        findings.append({"code": "NO_CAMERA", "severity": "error", "frame": scene.frame_start,
                         "message": "Shot has no active camera"})
    else:
        depsgraph = bpy.context.evaluated_depsgraph_get()
        for frame in _sample_frames(scene):
            scene.frame_set(frame)
            depsgraph = bpy.context.evaluated_depsgraph_get()
            for cid, root in registry.get("characters", {}).items():
                pts, own = _character_points(root)
                proj = [world_to_camera_view(scene, cam, p) for p in pts]
                in_front = [p for p in proj if p.z > 0]
                if not in_front:
                    findings.append({"code": "OUT_OF_FRAME", "severity": "warning", "frame": frame,
                                     "character_id": cid, "message": f"{cid} is behind the camera"})
                    continue
                xs = [p.x for p in in_front]
                ys = [p.y for p in in_front]
                x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
                if x1 < 0 or x0 > 1 or y1 < 0 or y0 > 1:
                    findings.append({"code": "OUT_OF_FRAME", "severity": "warning", "frame": frame,
                                     "character_id": cid, "message": f"{cid} is completely outside the frame"})
                    continue
                visible_w = max(0.0, min(1.0, x1) - max(0.0, x0))
                visible_h = max(0.0, min(1.0, y1) - max(0.0, y0))
                full = max(1e-6, (x1 - x0) * (y1 - y0))
                ratio = visible_w * visible_h / full
                if ratio < 0.6 and (y1 - y0) < 1.2:
                    findings.append({"code": "PARTIALLY_OUT_OF_FRAME", "severity": "info", "frame": frame,
                                     "character_id": cid, "value": round(ratio, 3),
                                     "message": f"only {ratio:.0%} of {cid} is inside the frame"})
                if (y1 - y0) < 0.08:
                    findings.append({"code": "SUBJECT_TOO_SMALL", "severity": "info", "frame": frame,
                                     "character_id": cid, "value": round(y1 - y0, 3),
                                     "message": f"{cid} occupies {(y1 - y0):.0%} of frame height"})

                # occlusion: ray from camera to the top of the character
                top = max(pts, key=lambda p: p.z)
                center = sum(pts, Vector()) / len(pts)
                target = center.lerp(top, 0.8)
                origin = cam.matrix_world.translation
                direction = (target - origin)
                dist = direction.length
                if dist > 1e-4:
                    hit, loc, _n, _i, obj, _m = scene.ray_cast(depsgraph, origin, direction.normalized(), distance=dist - 0.05)
                    if hit and obj is not None and obj.original not in own and not obj.name.startswith("VFX_"):
                        findings.append({"code": "SUBJECT_OCCLUDED", "severity": "warning", "frame": frame,
                                         "character_id": cid, "occluder": obj.name,
                                         "message": f"{cid} is blocked from camera by {obj.name}"})

                # ground penetration: ray against the terrain object only
                feet = min(p.z for p in pts)
                ground = bpy.data.objects.get("Env_Ground")
                if ground is not None:
                    g_eval = ground.evaluated_get(depsgraph)
                    inv = g_eval.matrix_world.inverted()
                    origin_w = Vector((center.x, center.y, feet + 50.0))
                    o_l = inv @ origin_w
                    d_l = (inv.to_3x3() @ Vector((0, 0, -1))).normalized()
                    hit, loc_l, *_ = g_eval.ray_cast(o_l, d_l, distance=200.0)
                    if hit:
                        gz = (g_eval.matrix_world @ loc_l).z
                        if gz - feet > 0.15:
                            findings.append({"code": "CHARACTER_BELOW_GROUND", "severity": "warning", "frame": frame,
                                             "character_id": cid, "value": round(gz - feet, 3),
                                             "message": f"{cid} feet are {gz - feet:.2f} m below terrain"})

            # camera inside geometry: cast in 6 directions, all hit back-faces close by
            origin = cam.matrix_world.translation
            inside = 0
            for d in (Vector((1, 0, 0)), Vector((-1, 0, 0)), Vector((0, 1, 0)), Vector((0, -1, 0)), Vector((0, 0, 1)), Vector((0, 0, -1))):
                hit, _loc, normal, *_ = scene.ray_cast(depsgraph, origin, d, distance=50.0)
                if hit and normal.dot(d) > 0:
                    inside += 1
            if inside >= 5:
                findings.append({"code": "CAMERA_INSIDE_GEOMETRY", "severity": "error", "frame": frame,
                                 "message": "camera appears to be inside a mesh"})

    # de-duplicate (same code/character): keep first frame, count occurrences
    merged = {}
    for f in findings:
        key = (f["code"], f.get("character_id"))
        if key in merged:
            merged[key]["frames"].append(f["frame"])
        else:
            f["frames"] = [f["frame"]]
            merged[key] = f
    report = {"shot_id": shot_id, "findings": list(merged.values()),
              "characters": sorted(registry.get("characters", {}).keys())}
    if report_path:
        with open(report_path, "w", encoding="utf-8") as fh:
            json.dump(report, fh, indent=2)
    return report
