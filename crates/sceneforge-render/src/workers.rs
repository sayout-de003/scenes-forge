use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use sceneforge_core::SceneForgeError;
use sceneforge_storage::{database::WorkerRecord, Database};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRegistrationRequest {
    pub worker_id: Option<String>,
    pub name: String,
    pub cpu_info: String,
    pub ram_bytes: u64,
    pub gpu_info: String,
    pub blender_version: String,
    pub render_engines: Vec<String>,
    pub disk_free_bytes: u64,
    pub os_name: String,
    pub supported_formats: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRegistrationResponse {
    pub worker: WorkerRecord,
    pub worker_token: String,
    /// Short-lived credential expiry; every heartbeat slides it forward by
    /// `WORKER_TOKEN_TTL_SECS`. An expired token requires re-registration.
    #[serde(default)]
    pub token_expires_at: Option<chrono::DateTime<Utc>>,
}

/// Sliding lifetime of a worker credential (PRD 24: short-lived worker credentials).
pub const WORKER_TOKEN_TTL_SECS: i64 = 15 * 60;

pub fn next_token_expiry() -> chrono::DateTime<Utc> {
    Utc::now() + chrono::Duration::seconds(WORKER_TOKEN_TTL_SECS)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Slide a worker's credential expiry forward (called on every authenticated heartbeat).
pub async fn refresh_worker_token(db: &Database, worker_id: &str) -> Result<(), SceneForgeError> {
    db.set_worker_token_expiry(worker_id, next_token_expiry()).await
}

pub fn hash_worker_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub async fn register_worker(
    db: &Database,
    req: WorkerRegistrationRequest,
) -> Result<WorkerRegistrationResponse, SceneForgeError> {
    if req.name.trim().is_empty() {
        return Err(SceneForgeError::Validation("worker name is required".into()));
    }
    if req.blender_version.trim().is_empty() {
        return Err(SceneForgeError::Validation(
            "blender_version is required".into(),
        ));
    }

    let id = req
        .worker_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("worker_{}", uuid::Uuid::new_v4().simple()));
    let raw_token = format!("sfw_{}_{}", id, uuid::Uuid::new_v4().simple());
    let token_hash = hash_worker_token(&raw_token);
    let now = Utc::now();

    let worker = WorkerRecord {
        id,
        name: req.name,
        status: "online".into(),
        cpu_info: req.cpu_info,
        ram_bytes: req.ram_bytes,
        gpu_info: req.gpu_info,
        blender_version: req.blender_version,
        render_engines: req.render_engines,
        disk_free_bytes: req.disk_free_bytes,
        os_name: req.os_name,
        current_workload: 0,
        supported_formats: req.supported_formats,
        last_heartbeat_at: now,
        registered_at: now,
    };

    db.upsert_worker(&worker, &token_hash).await?;
    let expires = next_token_expiry();
    db.set_worker_token_expiry(&worker.id, expires).await?;
    Ok(WorkerRegistrationResponse {
        worker,
        worker_token: raw_token,
        token_expires_at: Some(expires),
    })
}

pub async fn verify_worker_token(
    db: &Database,
    worker_id: &str,
    bearer_token: &str,
) -> Result<bool, SceneForgeError> {
    let Some((expected_hash, expires_at)) = db.get_worker_credentials(worker_id).await? else {
        return Ok(false);
    };
    if let Some(exp) = expires_at {
        if exp <= Utc::now() {
            return Ok(false);
        }
    }
    Ok(constant_time_eq(
        hash_worker_token(bearer_token).as_bytes(),
        expected_hash.as_bytes(),
    ))
}
