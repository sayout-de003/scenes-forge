"""Strict operation validation for the Blender execution boundary.
Rejects unknown operation types or untrusted code execution (PRD Section 16.2 & 24).
"""

ALLOWED_OPERATIONS = {
    "init_scene",
    "create_environment",
    "create_character",
    "attach_prop",
    "apply_animation",
    "setup_camera",
    "setup_lighting",
    "create_vfx",
    "create_2d_layer",
    "apply_facial",
}


def validate_operations_payload(payload: dict) -> list[dict]:
    if not isinstance(payload, dict):
        raise ValueError("Compiled shot payload must be a JSON object")
    ops = payload.get("operations")
    if not isinstance(ops, list) or not ops:
        raise ValueError("Compiled shot payload must contain non-empty 'operations' list")

    for idx, op in enumerate(ops):
        if not isinstance(op, dict):
            raise ValueError(f"Operation #{idx} must be a dict")
        op_name = op.get("op")
        if op_name not in ALLOWED_OPERATIONS:
            raise ValueError(f"Disallowed or unknown renderer operation: {op_name!r}")

    return ops
