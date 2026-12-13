use std::path::Path;

use chrono::Utc;
use sceneforge_core::{
    assets::{AssetKind, AssetLicense, AssetRecord},
    SceneForgeError,
};
use sceneforge_storage::{Database, StorageLayout};
use tokio::fs;

use crate::licensing::validate_license;

/// Import a local file (GLB, glTF, SVG, PNG, WAV, SRT, BLEND) into content-addressed storage
/// without overwriting existing originals (PRD Section 21.3).
pub async fn import_asset_file(
    db: &Database,
    storage: &StorageLayout,
    asset_id: &str,
    name: &str,
    kind: AssetKind,
    source_path: &Path,
    tags: Vec<String>,
    license: AssetLicense,
) -> Result<AssetRecord, SceneForgeError> {
    validate_license(&license, false)?;

    let bytes = fs::read(source_path).await.map_err(|e| {
        SceneForgeError::Asset(format!("failed to read {}: {e}", source_path.display()))
    })?;
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("bin")
        .to_lowercase();

    let category = match kind {
        AssetKind::Character => "characters",
        AssetKind::Environment => "environments",
        AssetKind::Prop => "props",
        AssetKind::Material => "materials",
        AssetKind::Animation => "animations",
        AssetKind::Vfx => "vfx",
        AssetKind::Audio => "audio",
        AssetKind::Subtitle => "subtitles",
        AssetKind::Sprite2d => "sprite2d",
        AssetKind::Hdri => "hdris",
        AssetKind::Texture => "textures",
        AssetKind::Model => "models",
    };

    let (sha256, storage_path, size_bytes) = storage
        .store_content_addressed(category, &ext, &bytes)
        .await?;

    let existing = db.get_asset(asset_id).await?;
    let (version, parent_version, summary) = match existing {
        Some(prev) => (
            prev.version + 1,
            Some(prev.version),
            format!("Imported new version from {}", source_path.display()),
        ),
        None => (
            1,
            None,
            format!("Initial import from {}", source_path.display()),
        ),
    };

    let now = Utc::now();
    let rec = AssetRecord {
        id: asset_id.to_string(),
        name: name.to_string(),
        kind,
        format: ext,
        version,
        sha256,
        storage_path,
        size_bytes,
        tags,
        license,
        metadata: serde_json::json!({ "imported_from": source_path.display().to_string() }),
        created_at: now,
        updated_at: now,
    };

    db.insert_asset_with_version(&rec, parent_version, &summary)
        .await?;
    Ok(rec)
}
