//! Worker-side asset cache.
//!
//! Bundles are downloaded once into `<cache_root>/<asset_id>/` and reused by
//! later jobs. Every file is SHA-256 verified; a `.complete` marker holding
//! the bundle content hash makes re-validation cheap.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tracing::info;

use sceneforge_core::SceneForgeError;
use sceneforge_render::WorkerAssetBundle;

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, SceneForgeError> {
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(SceneForgeError::Worker(format!("unsafe asset path from server: {rel}")));
    }
    Ok(root.join(p))
}

async fn file_sha256(path: &Path) -> Option<String> {
    sceneforge_storage::sha256_file(path).await.ok()
}

/// Ensure all bundles are present locally; returns `asset_id -> bundle dir`.
pub async fn ensure_bundles(
    client: &reqwest::Client,
    base_url: &str,
    worker_id: &str,
    worker_token: &str,
    cache_root: &Path,
    bundles: &[WorkerAssetBundle],
) -> Result<BTreeMap<String, PathBuf>, SceneForgeError> {
    let mut out = BTreeMap::new();
    for b in bundles {
        let id = sceneforge_storage::filesystem::sanitize_segment(&b.asset_id)
            .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
        let dir = cache_root.join(&id);
        let marker = dir.join(".complete");
        let cached = tokio::fs::read_to_string(&marker).await.ok();
        if cached.as_deref() != Some(b.content_hash.as_str()) {
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
            for f in &b.files {
                let dest = safe_join(&dir, &f.path)?;
                if file_sha256(&dest).await.as_deref() == Some(f.sha256.as_str()) {
                    continue;
                }
                download_verified(client, base_url, worker_id, worker_token, &b.asset_id, &f.path, &f.sha256, &dest)
                    .await?;
            }
            tokio::fs::write(&marker, &b.content_hash)
                .await
                .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
            info!(asset_id = %b.asset_id, files = b.files.len(), "Asset bundle cached");
        }
        out.insert(b.asset_id.clone(), dir);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn download_verified(
    client: &reqwest::Client,
    base_url: &str,
    worker_id: &str,
    worker_token: &str,
    asset_id: &str,
    rel: &str,
    expected_sha: &str,
    dest: &Path,
) -> Result<(), SceneForgeError> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    }
    let encoded: String = rel
        .split('/')
        .map(|seg| {
            seg.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/");
    let url = format!("{base_url}/api/v1/workers/assets/{asset_id}/files/{encoded}");
    let resp = client
        .get(&url)
        .header("X-Worker-Id", worker_id)
        .bearer_auth(worker_token)
        .send()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("asset download {rel}: {e}")))?;
    if !resp.status().is_success() {
        return Err(SceneForgeError::Worker(format!("asset download {rel}: HTTP {}", resp.status())));
    }
    let tmp = dest.with_extension("sfpart");
    let mut out = tokio::fs::File::create(&tmp)
        .await
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| SceneForgeError::Worker(format!("asset stream {rel}: {e}")))?;
        hasher.update(&chunk);
        out.write_all(&chunk)
            .await
            .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    }
    out.flush().await.map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    drop(out);
    let got = hex::encode(hasher.finalize());
    if got != expected_sha {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(SceneForgeError::Worker(format!(
            "asset {asset_id}/{rel} failed SHA-256 verification"
        )));
    }
    tokio::fs::rename(&tmp, dest)
        .await
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    Ok(())
}
