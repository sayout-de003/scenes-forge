use std::path::PathBuf;

use sceneforge_core::{CompiledShot, SceneForgeError};
use tokio::fs;

use crate::filesystem::{sanitize_segment, StorageLayout};

/// Zstd-compressed shot-level compilation cache (PRD Section 4.1 & 8.3).
#[derive(Debug, Clone)]
pub struct CompiledSceneCache {
    layout: StorageLayout,
}

impl CompiledSceneCache {
    pub fn new(layout: StorageLayout) -> Self {
        Self { layout }
    }

    fn cache_path(
        &self,
        project_id: &str,
        shot_id: &str,
        dep_hash: &str,
    ) -> Result<PathBuf, SceneForgeError> {
        let pid = sanitize_segment(project_id)?;
        let sid = sanitize_segment(shot_id)?;
        let dh = sanitize_segment(dep_hash)?;
        Ok(self
            .layout
            .cache_dir()
            .join(pid)
            .join(format!("{sid}_{dh}.json.zst")))
    }

    pub async fn get_shot(
        &self,
        project_id: &str,
        shot_id: &str,
        dep_hash: &str,
    ) -> Result<Option<CompiledShot>, SceneForgeError> {
        let path = self.cache_path(project_id, shot_id, dep_hash)?;
        if !fs::try_exists(&path).await.unwrap_or(false) {
            return Ok(None);
        }
        let compressed = fs::read(&path)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("read cache: {e}")))?;
        let decompressed = tokio::task::spawn_blocking(move || zstd::decode_all(&compressed[..]))
            .await
            .map_err(|e| SceneForgeError::Internal(format!("zstd task: {e}")))?
            .map_err(|e| SceneForgeError::Storage(format!("zstd decode: {e}")))?;
        let shot: CompiledShot = serde_json::from_slice(&decompressed)
            .map_err(|e| SceneForgeError::Storage(format!("cache deserialize: {e}")))?;
        Ok(Some(shot))
    }

    pub async fn put_shot(
        &self,
        project_id: &str,
        shot: &CompiledShot,
    ) -> Result<(), SceneForgeError> {
        let path = self.cache_path(project_id, &shot.shot_id, &shot.dependency_hash)?;
        let raw = serde_json::to_vec(shot)
            .map_err(|e| SceneForgeError::Storage(format!("cache serialize: {e}")))?;
        let compressed = tokio::task::spawn_blocking(move || zstd::encode_all(&raw[..], 3))
            .await
            .map_err(|e| SceneForgeError::Internal(format!("zstd task: {e}")))?
            .map_err(|e| SceneForgeError::Storage(format!("zstd encode: {e}")))?;
        self.layout.write_atomic(&path, &compressed).await
    }
}
