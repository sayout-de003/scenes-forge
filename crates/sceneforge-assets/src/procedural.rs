use sceneforge_core::scene_ir::{
    CharacterAppearanceIR, CharacterProportionsIR, CharacterSpecIR, PbrMaterialIR,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateCharacterRequest {
    pub id: String,
    pub name: String,
    pub archetype: String,
    pub height_meters: Option<f32>,
    pub scale: Option<f32>,
    pub skin_color: Option<[f32; 4]>,
    pub primary_outfit_color: Option<[f32; 4]>,
    pub accent_color: Option<[f32; 4]>,
    pub outfit_style: Option<String>,
    pub accessories: Option<Vec<String>>,
    pub emission_strength: Option<f32>,
}

/// Deterministically synthesize a procedural `CharacterSpecIR` without any external AI API (PRD Section 9.2/9.3).
pub fn generate_procedural_character(req: GenerateCharacterRequest) -> CharacterSpecIR {
    let arch = req.archetype.to_lowercase();
    let is_creature = arch.contains("creature") || arch.contains("monster") || arch.contains("giant");
    let default_height = if is_creature { 4.2 } else { 1.75 };
    let default_scale = if is_creature { 2.0 } else { 1.0 };

    CharacterSpecIR { model: Default::default(),
        id: req.id,
        name: req.name,
        archetype: req.archetype,
        version: 1,
        asset_id: None,
        proportions: CharacterProportionsIR {
            height_meters: req.height_meters.unwrap_or(default_height),
            scale: req.scale.unwrap_or(default_scale),
            build_factor: if is_creature { 1.45 } else { 1.0 },
        },
        appearance: CharacterAppearanceIR {
            skin_color: req.skin_color.unwrap_or(if is_creature {
                [0.20, 0.26, 0.23, 1.0]
            } else {
                [0.77, 0.57, 0.44, 1.0]
            }),
            primary_outfit_color: req.primary_outfit_color.unwrap_or([0.16, 0.28, 0.48, 1.0]),
            accent_color: req.accent_color.unwrap_or([0.85, 0.65, 0.22, 1.0]),
            hair_color: [0.11, 0.08, 0.07, 1.0],
            outfit_style: req.outfit_style.unwrap_or_else(|| {
                if is_creature {
                    "moss_stone_antlers".into()
                } else {
                    "tunic_cloak_armguards".into()
                }
            }),
            accessories: req.accessories.unwrap_or_default(),
            material: PbrMaterialIR {
                roughness: if is_creature { 0.72 } else { 0.50 },
                metallic: 0.1,
                emission_color: req.accent_color.unwrap_or([0.3, 0.85, 0.95, 1.0]),
                emission_strength: req.emission_strength.unwrap_or(if is_creature { 1.8 } else { 0.0 }),
                subsurface_weight: if is_creature { 0.0 } else { 0.1 },
            },
        },
        rig_type: if is_creature {
            "creature_colossus".into()
        } else {
            "biped_hero".into()
        },
        default_expression: "neutral".into(),
        initial_position: [0.0, 0.0, 0.0],
        initial_rotation: [0.0, 0.0, 0.0],
    }
}

pub fn character_identity_hash(spec: &CharacterSpecIR) -> String {
    let mut hasher = Sha256::new();
    hasher.update(spec.id.as_bytes());
    hasher.update(spec.archetype.as_bytes());
    hasher.update(serde_json::to_vec(&spec.proportions).unwrap_or_default());
    hasher.update(serde_json::to_vec(&spec.appearance).unwrap_or_default());
    hex::encode(hasher.finalize())
}
