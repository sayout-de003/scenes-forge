use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Classification of reusable or generated assets in the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Character,
    Environment,
    Prop,
    Material,
    Animation,
    Vfx,
    Audio,
    Subtitle,
    Sprite2d,
    /// Image-based lighting environment map (HDR/EXR).
    Hdri,
    /// PBR texture set (diffuse/roughness/normal/displacement/AO).
    Texture,
    /// Generic scanned / modelled 3D model (trees, rocks, set dressing).
    Model,
}

/// Licensing and provenance metadata required by PRD Section 25.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AssetLicense {
    pub spdx_id: String,
    pub commercial_use: bool,
    pub redistribution_allowed: bool,
    pub attribution: Option<String>,
    pub source_url: Option<String>,
    pub provenance_note: String,
}

impl Default for AssetLicense {
    fn default() -> Self {
        Self {
            spdx_id: "CC0-1.0".to_string(),
            commercial_use: true,
            redistribution_allowed: true,
            attribution: None,
            source_url: None,
            provenance_note: "Procedural SceneForge asset".to_string(),
        }
    }
}

/// Canonical asset entry in the SQLite registry & content-addressed storage.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AssetRecord {
    pub id: String,
    pub name: String,
    pub kind: AssetKind,
    pub format: String,
    pub version: u32,
    pub sha256: String,
    pub storage_path: String,
    pub size_bytes: u64,
    pub tags: Vec<String>,
    pub license: AssetLicense,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Immutable version snapshot of an asset so originals are never overwritten.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AssetVersionRecord {
    pub id: String,
    pub asset_id: String,
    pub version: u32,
    pub sha256: String,
    pub storage_path: String,
    pub parent_version: Option<u32>,
    pub change_summary: String,
    pub created_at: DateTime<Utc>,
}

/// Project-scoped manifest of every asset used in a production.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AssetManifest {
    pub project_id: String,
    pub generated_at: DateTime<Utc>,
    pub assets: Vec<AssetRecord>,
}
