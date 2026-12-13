use sha2::{Digest, Sha256};

use sceneforge_core::{scene_ir::ShotSpecIR, SceneIR};

/// Compute a deterministic dependency hash for an individual shot.
/// Only assets/characters/environments referenced by this shot affect its hash,
/// ensuring unrelated edits never invalidate other shots (PRD Section 8.3).
pub fn shot_dependency_hash(scene: &SceneIR, shot: &ShotSpecIR) -> String {
    let mut hasher = Sha256::new();
    hasher.update(scene.schema_version.as_bytes());
    hasher.update(scene.project_id.as_bytes());
    hasher.update(serde_json::to_vec(&scene.project).unwrap_or_default());
    hasher.update(serde_json::to_vec(&scene.render_settings).unwrap_or_default());
    hasher.update(serde_json::to_vec(shot).unwrap_or_default());

    if let Some(env) = scene
        .environments
        .iter()
        .find(|e| e.id == shot.environment)
    {
        hasher.update(serde_json::to_vec(env).unwrap_or_default());
    }

    for cid in &shot.characters {
        if let Some(ch) = scene.characters.iter().find(|c| c.id == *cid) {
            hasher.update(serde_json::to_vec(ch).unwrap_or_default());
        }
        for prop in scene
            .props
            .iter()
            .filter(|p| p.attach_to_character.as_deref() == Some(cid.as_str()))
        {
            hasher.update(serde_json::to_vec(prop).unwrap_or_default());
        }
    }

    hex::encode(hasher.finalize())
}
