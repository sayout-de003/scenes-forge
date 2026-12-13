use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use sceneforge_core::SceneForgeError;

/// Compute hex SHA-256 of an in-memory byte slice.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Stream-hash a file without loading it completely into RAM.
pub async fn sha256_file(path: &Path) -> Result<String, SceneForgeError> {
    let mut file = fs::File::open(path)
        .await
        .map_err(|e| SceneForgeError::Storage(format!("open {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Sanitize a relative identifier so it cannot traverse directories.
pub fn sanitize_segment(segment: &str) -> Result<String, SceneForgeError> {
    if segment.is_empty() || segment.contains('/') || segment.contains('\\') {
        return Err(SceneForgeError::Validation(format!(
            "invalid path segment: {segment}"
        )));
    }
    let p = Path::new(segment);
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            _ => {
                return Err(SceneForgeError::Validation(format!(
                    "unsafe path segment: {segment}"
                )))
            }
        }
    }
    Ok(segment.to_string())
}

/// Content-addressed storage layout matching PRD Section 21.2.
#[derive(Debug, Clone)]
pub struct StorageLayout {
    root: PathBuf,
}

impl StorageLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn ensure_base_dirs(&self) -> Result<(), SceneForgeError> {
        let dirs = [
            self.root.join("projects"),
            self.root.join("assets/characters"),
            self.root.join("assets/environments"),
            self.root.join("assets/props"),
            self.root.join("assets/materials"),
            self.root.join("assets/animations"),
            self.root.join("assets/vfx"),
            self.root.join("assets/audio"),
            self.root.join("assets/subtitles"),
            self.root.join("assets/sprite2d"),
            self.root.join("cache/compiled_scenes"),
            self.root.join("cache/imported_assets"),
            self.root.join("cache/render_previews"),
            self.root.join("workers/job_artifacts"),
        ];
        for dir in dirs {
            fs::create_dir_all(&dir).await.map_err(|e| {
                SceneForgeError::Storage(format!("create_dir_all {}: {e}", dir.display()))
            })?;
        }
        Ok(())
    }

    pub async fn ensure_project_dirs(&self, project_id: &str) -> Result<PathBuf, SceneForgeError> {
        let pid = sanitize_segment(project_id)?;
        let base = self.root.join("projects").join(pid);
        for sub in [
            "sceneir",
            "storyboard",
            "characters",
            "environments",
            "shots",
            "renders",
            "audio",
            "exports",
        ] {
            fs::create_dir_all(base.join(sub)).await.map_err(|e| {
                SceneForgeError::Storage(format!("create project subdir {sub}: {e}"))
            })?;
        }
        Ok(base)
    }

    pub fn project_dir(&self, project_id: &str) -> Result<PathBuf, SceneForgeError> {
        Ok(self.root.join("projects").join(sanitize_segment(project_id)?))
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache/compiled_scenes")
    }

    pub fn worker_job_dir(&self, job_id: &str) -> Result<PathBuf, SceneForgeError> {
        Ok(self
            .root
            .join("workers/job_artifacts")
            .join(sanitize_segment(job_id)?))
    }

    /// Resolve a stored relative path safely inside `root`.
    pub fn resolve_safe(&self, rel_path: &str) -> Result<PathBuf, SceneForgeError> {
        let rel = Path::new(rel_path);
        for comp in rel.components() {
            match comp {
                Component::Normal(_) => {}
                _ => {
                    return Err(SceneForgeError::Validation(format!(
                        "unsafe relative storage path: {rel_path}"
                    )))
                }
            }
        }
        Ok(self.root.join(rel))
    }

    /// Write bytes atomically using a temporary sibling file + rename.
    pub async fn write_atomic(&self, abs_path: &Path, bytes: &[u8]) -> Result<(), SceneForgeError> {
        if let Some(parent) = abs_path.parent() {
            fs::create_dir_all(parent).await.map_err(|e| {
                SceneForgeError::Storage(format!("create parent {}: {e}", parent.display()))
            })?;
        }
        let tmp_name = format!(
            ".{}.tmp-{}",
            abs_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file"),
            uuid::Uuid::new_v4()
        );
        let tmp_path = abs_path.with_file_name(tmp_name);
        let mut file = fs::File::create(&tmp_path).await.map_err(|e| {
            SceneForgeError::Storage(format!("create temp {}: {e}", tmp_path.display()))
        })?;
        file.write_all(bytes)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("write temp: {e}")))?;
        file.sync_all()
            .await
            .map_err(|e| SceneForgeError::Storage(format!("sync temp: {e}")))?;
        drop(file);
        fs::rename(&tmp_path, abs_path).await.map_err(|e| {
            SceneForgeError::Storage(format!("rename to {}: {e}", abs_path.display()))
        })?;
        Ok(())
    }

    /// Store an asset blob in content-addressed storage and return `(sha256, relative_path, size)`.
    pub async fn store_content_addressed(
        &self,
        category: &str,
        ext: &str,
        bytes: &[u8],
    ) -> Result<(String, String, u64), SceneForgeError> {
        let cat = sanitize_segment(category)?;
        let clean_ext = sanitize_segment(ext.trim_start_matches('.'))?;
        let hash = sha256_bytes(bytes);
        let rel = format!("assets/{cat}/{hash}.{clean_ext}");
        let abs = self.root.join(&rel);
        if !fs::try_exists(&abs).await.unwrap_or(false) {
            self.write_atomic(&abs, bytes).await?;
        }
        Ok((hash, rel, bytes.len() as u64))
    }
}
