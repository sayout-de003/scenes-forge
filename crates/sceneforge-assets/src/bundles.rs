//! Multi-file asset bundles (PRD 21.2 / 21.3).
//!
//! Professional assets are rarely one file: a glTF character references a
//! `.bin` buffer and a dozen textures, a PBR material is five maps. A bundle
//! stores every file under `assets/bundles/<asset_id>/<relative path>` with a
//! per-file SHA-256, and its manifest is kept in the asset record metadata.
//! Workers download bundles file-by-file and verify every hash.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use futures::StreamExt;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use sceneforge_core::{
    assets::{AssetKind, AssetLicense, AssetRecord},
    SceneForgeError,
};
use sceneforge_storage::{sha256_bytes, Database, StorageLayout};

use crate::licensing::validate_license;

/// Hard cap for any single downloaded file (protects the 8 GB VPS disk).
pub const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
/// Hard cap for a whole bundle.
pub const MAX_BUNDLE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct BundleFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
pub struct BundleManifest {
    pub files: Vec<BundleFile>,
    /// Primary file (model / HDRI) inside the bundle.
    #[serde(default)]
    pub entry: Option<String>,
    /// Semantic roles, e.g. `diffuse -> textures/x_diff_2k.jpg`.
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
}

impl BundleManifest {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    /// Deterministic hash of the bundle contents.
    pub fn content_hash(&self) -> String {
        let mut files = self.files.clone();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let canon = serde_json::to_vec(&files).unwrap_or_default();
        sha256_bytes(&canon)
    }
}

/// Validate a bundle-relative path (no absolute paths, no `..`).
pub fn safe_relative(path: &str) -> Result<PathBuf, SceneForgeError> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() {
        return Err(SceneForgeError::Validation(format!("unsafe bundle path: {path}")));
    }
    for c in p.components() {
        if !matches!(c, Component::Normal(_)) {
            return Err(SceneForgeError::Validation(format!("unsafe bundle path: {path}")));
        }
    }
    Ok(p.to_path_buf())
}

pub fn bundle_rel_dir(asset_id: &str) -> Result<String, SceneForgeError> {
    let id = sceneforge_storage::filesystem::sanitize_segment(asset_id)?;
    Ok(format!("assets/bundles/{id}"))
}

/// Accumulates files for one bundle on disk.
pub struct BundleWriter {
    pub asset_id: String,
    pub dir: PathBuf,
    pub manifest: BundleManifest,
}

impl BundleWriter {
    pub async fn new(storage: &StorageLayout, asset_id: &str) -> Result<Self, SceneForgeError> {
        let rel = bundle_rel_dir(asset_id)?;
        let dir = storage.resolve_safe(&rel)?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("create bundle dir: {e}")))?;
        Ok(Self {
            asset_id: asset_id.to_string(),
            dir,
            manifest: BundleManifest::default(),
        })
    }

    /// Stream a URL into the bundle at `rel_path`, hashing as it goes.
    pub async fn download(
        &mut self,
        client: &reqwest::Client,
        url: &str,
        rel_path: &str,
    ) -> Result<(), SceneForgeError> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(SceneForgeError::Validation(format!("only http(s) URLs are allowed: {url}")));
        }
        let rel = safe_relative(rel_path)?;
        let dest = self.dir.join(&rel);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        }
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| SceneForgeError::Asset(format!("download {url}: {e}")))?;
        if !resp.status().is_success() {
            return Err(SceneForgeError::Asset(format!("download {url}: HTTP {}", resp.status())));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_FILE_BYTES {
                return Err(SceneForgeError::Asset(format!("{url} exceeds the {MAX_FILE_BYTES} byte limit")));
            }
        }

        let tmp = dest.with_extension(format!("part-{}", uuid::Uuid::new_v4().simple()));
        let mut out = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut size: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(SceneForgeError::Asset(format!("download {url}: {e}")));
                }
            };
            size += chunk.len() as u64;
            if size > MAX_FILE_BYTES || self.manifest.total_size() + size > MAX_BUNDLE_BYTES {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(SceneForgeError::Asset("asset exceeds size limits".into()));
            }
            hasher.update(&chunk);
            if let Err(e) = out.write_all(&chunk).await {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(SceneForgeError::Storage(e.to_string()));
            }
        }
        out.flush().await.map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        drop(out);
        tokio::fs::rename(&tmp, &dest)
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;

        self.push(rel_path, hex::encode(hasher.finalize()), size);
        Ok(())
    }

    /// Copy a local file into the bundle.
    pub async fn add_local(&mut self, source: &Path, rel_path: &str) -> Result<(), SceneForgeError> {
        let rel = safe_relative(rel_path)?;
        let dest = self.dir.join(&rel);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        }
        let size = tokio::fs::copy(source, &dest)
            .await
            .map_err(|e| SceneForgeError::Asset(format!("copy {}: {e}", source.display())))?;
        if size > MAX_FILE_BYTES {
            let _ = tokio::fs::remove_file(&dest).await;
            return Err(SceneForgeError::Asset("file exceeds size limit".into()));
        }
        let sha = sceneforge_storage::sha256_file(&dest).await?;
        self.push(rel_path, sha, size);
        Ok(())
    }

    fn push(&mut self, rel_path: &str, sha256: String, size: u64) {
        self.manifest.files.retain(|f| f.path != rel_path);
        self.manifest.files.push(BundleFile {
            path: rel_path.to_string(),
            sha256,
            size,
        });
    }

    /// Register the finished bundle in the asset registry (versioned, never overwriting).
    #[allow(clippy::too_many_arguments)]
    pub async fn register(
        self,
        db: &Database,
        name: &str,
        kind: AssetKind,
        tags: Vec<String>,
        license: AssetLicense,
        extra_metadata: serde_json::Value,
    ) -> Result<AssetRecord, SceneForgeError> {
        validate_license(&license, false)?;
        if self.manifest.files.is_empty() {
            return Err(SceneForgeError::Asset("bundle contains no files".into()));
        }
        let content_hash = self.manifest.content_hash();
        let existing = db.get_asset(&self.asset_id).await?;
        if let Some(prev) = &existing {
            if prev.sha256 == content_hash {
                return Ok(prev.clone());
            }
        }
        let (version, parent) = match &existing {
            Some(prev) => (prev.version + 1, Some(prev.version)),
            None => (1, None),
        };
        let now = Utc::now();
        let mut metadata = serde_json::json!({ "bundle": self.manifest });
        if let (Some(obj), Some(extra)) = (metadata.as_object_mut(), extra_metadata.as_object()) {
            for (k, v) in extra {
                obj.insert(k.clone(), v.clone());
            }
        }
        let rec = AssetRecord {
            id: self.asset_id.clone(),
            name: name.to_string(),
            kind,
            format: "bundle".into(),
            version,
            sha256: content_hash,
            storage_path: bundle_rel_dir(&self.asset_id)?,
            size_bytes: self.manifest.total_size(),
            tags,
            license,
            metadata,
            created_at: existing.as_ref().map(|e| e.created_at).unwrap_or(now),
            updated_at: now,
        };
        db.insert_asset_with_version(&rec, parent, "Imported asset bundle").await?;
        Ok(rec)
    }
}

/// Read a bundle manifest from an asset record.
pub fn manifest_of(asset: &AssetRecord) -> Option<BundleManifest> {
    if asset.format != "bundle" {
        return None;
    }
    serde_json::from_value(asset.metadata.get("bundle")?.clone()).ok()
}

/// Model-ish file extensions Blender can import.
pub fn is_model_file(path: &str) -> bool {
    let l = path.to_lowercase();
    [".glb", ".gltf", ".fbx", ".blend", ".obj", ".usd", ".usdz", ".usdc"]
        .iter()
        .any(|e| l.ends_with(e))
}

pub fn http_client() -> Result<reqwest::Client, SceneForgeError> {
    reqwest::Client::builder()
        .user_agent("SceneForge-AssetFetcher/2.0")
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| SceneForgeError::Internal(e.to_string()))
}
