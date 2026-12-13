use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};

use sceneforge_core::{CompiledScene, CompiledShot, SceneForgeError};
use sceneforge_storage::{
    artifacts::ArtifactRecord,
    database::{RenderFrameRecord, RenderJobRecord},
    sha256_bytes, Database, StorageLayout,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerEvent {
    pub project_id: Option<String>,
    pub job_id: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimedJobPayload {
    pub job: RenderJobRecord,
    pub compiled_shot: CompiledShot,
    pub pending_frames: Vec<u32>,
    pub blend_output_filename: String,
    /// Asset bundles (models, HDRIs, textures, motion clips) the shot needs.
    #[serde(default)]
    pub assets: Vec<WorkerAssetBundle>,
}

/// A bundle a worker must download (and verify) before rendering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerAssetBundle {
    pub asset_id: String,
    pub content_hash: String,
    pub entry: Option<String>,
    pub roles: std::collections::BTreeMap<String, String>,
    pub files: Vec<WorkerAssetFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerAssetFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// Accept raw `.blend` files plus zstd-compressed (Blender >= 3.0 default when
/// compression is on, and Blender 5.x default) and legacy gzip-compressed files.
pub fn is_valid_blend_header(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    bytes.starts_with(b"BLENDER")
        || bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
        || bytes.starts_with(&[0x1F, 0x8B])
}

/// Bounded render scheduler & job coordinator (PRD Section 4.3, 17).
#[derive(Clone)]
pub struct RenderScheduler {
    db: Database,
    storage: StorageLayout,
    events_tx: broadcast::Sender<SchedulerEvent>,
    dispatch_tx: mpsc::Sender<String>,
}

impl RenderScheduler {
    pub fn new(
        db: Database,
        storage: StorageLayout,
        events_tx: broadcast::Sender<SchedulerEvent>,
    ) -> (Self, mpsc::Receiver<String>) {
        // Bounded channel per PRD 4.3 (never unbounded queues).
        let (dispatch_tx, dispatch_rx) = mpsc::channel(256);
        (
            Self {
                db,
                storage,
                events_tx,
                dispatch_tx,
            },
            dispatch_rx,
        )
    }

    pub fn events_sender(&self) -> broadcast::Sender<SchedulerEvent> {
        self.events_tx.clone()
    }

    async fn emit(&self, project_id: Option<&str>, job_id: Option<&str>, kind: &str, payload: serde_json::Value) {
        let _ = self.db.record_event(project_id, job_id, kind, &payload).await;
        let _ = self.events_tx.send(SchedulerEvent {
            project_id: project_id.map(ToString::to_string),
            job_id: job_id.map(ToString::to_string),
            event_type: kind.to_string(),
            payload,
        });
    }

    /// Enqueue a shot render job idempotently and persist its compiled shot bundle for workers.
    pub async fn submit_shot_job(
        &self,
        compiled: &CompiledScene,
        shot_id: &str,
    ) -> Result<RenderJobRecord, SceneForgeError> {
        let shot = compiled
            .shots
            .iter()
            .find(|s| s.shot_id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("compiled shot {shot_id}")))?;

        // Idempotency: return existing active/completed job with identical shot & dependency hash.
        let existing_jobs = self.db.list_render_jobs(Some(&compiled.project_id)).await?;
        if let Some(existing) = existing_jobs.into_iter().find(|j| {
            j.shot_id == shot_id
                && j.compiled_scene_hash == shot.dependency_hash
                && j.status != "CANCELLED"
                && j.status != "FAILED"
        }) {
            return Ok(existing);
        }

        let job_id = format!("job_{}", uuid::Uuid::new_v4().simple());
        let local_end = (shot.frame_end - shot.frame_start + 1).max(1);
        let now = Utc::now();
        let profile_str = serde_json::to_string(&compiled.render_profile)
            .unwrap_or_else(|_| "\"preview\"".into())
            .trim_matches('"')
            .to_string();

        let job = RenderJobRecord {
            id: job_id.clone(),
            project_id: compiled.project_id.clone(),
            shot_id: shot_id.to_string(),
            worker_id: None,
            status: "QUEUED".into(),
            render_profile: profile_str,
            frame_start: 1,
            frame_end: local_end,
            completed_frames: 0,
            failed_frames: 0,
            attempt: 0,
            max_attempts: 3,
            compiled_scene_hash: shot.dependency_hash.clone(),
            blend_artifact_id: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        };

        // Store the compiled shot bundle so any worker claiming this job can download it.
        let job_dir = self.storage.worker_job_dir(&job_id)?;
        let bundle_path = job_dir.join("compiled_shot.json");
        let bundle_bytes = serde_json::to_vec_pretty(shot)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        self.storage.write_atomic(&bundle_path, &bundle_bytes).await?;

        self.db.create_render_job(&job).await?;
        let _ = self.dispatch_tx.try_send(job_id.clone());
        self.emit(
            Some(&job.project_id),
            Some(&job.id),
            "render_job.queued",
            serde_json::json!({ "shot_id": shot_id, "frames": local_end }),
        )
        .await;

        Ok(job)
    }

    pub async fn claim_next_job(
        &self,
        worker_id: &str,
    ) -> Result<Option<ClaimedJobPayload>, SceneForgeError> {
        let Some(job) = self.db.claim_next_render_job(worker_id).await? else {
            return Ok(None);
        };
        let bundle_path = self.storage.worker_job_dir(&job.id)?.join("compiled_shot.json");
        let bytes = tokio::fs::read(&bundle_path)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("read compiled_shot bundle: {e}")))?;
        let compiled_shot: CompiledShot = serde_json::from_slice(&bytes)
            .map_err(|e| SceneForgeError::Storage(format!("parse compiled_shot bundle: {e}")))?;

        let frames = self.db.list_render_frames(&job.id).await?;
        let pending_frames: Vec<u32> = frames
            .into_iter()
            .filter(|f| f.status != "COMPLETED")
            .map(|f| f.frame_number)
            .collect();

        self.emit(
            Some(&job.project_id),
            Some(&job.id),
            "render_job.assigned",
            serde_json::json!({ "worker_id": worker_id, "pending_frames": pending_frames.len() }),
        )
        .await;

        let assets = self.resolve_asset_bundles(&compiled_shot).await?;

        Ok(Some(ClaimedJobPayload {
            blend_output_filename: format!("{}_{}.blend", job.project_id, job.shot_id),
            job,
            compiled_shot,
            pending_frames,
            assets,
        }))
    }

    /// Resolve every bundle referenced by a compiled shot. Missing assets fail
    /// fast here rather than deep inside Blender.
    pub async fn resolve_asset_bundles(
        &self,
        shot: &CompiledShot,
    ) -> Result<Vec<WorkerAssetBundle>, SceneForgeError> {
        let mut out = Vec::new();
        for id in shot.referenced_asset_ids() {
            let asset = self
                .db
                .get_asset(&id)
                .await?
                .ok_or_else(|| SceneForgeError::NotFound(format!("asset '{id}' referenced by shot {}", shot.shot_id)))?;
            if asset.format != "bundle" {
                continue; // SceneIR-only library presets have no files
            }
            let b = asset.metadata.get("bundle").cloned().unwrap_or_default();
            let files: Vec<WorkerAssetFile> = serde_json::from_value(b.get("files").cloned().unwrap_or_default())
                .map_err(|e| SceneForgeError::Internal(format!("bad bundle manifest for {id}: {e}")))?;
            out.push(WorkerAssetBundle {
                asset_id: id,
                content_hash: asset.sha256,
                entry: b.get("entry").and_then(|e| e.as_str()).map(String::from),
                roles: serde_json::from_value(b.get("roles").cloned().unwrap_or_default()).unwrap_or_default(),
                files,
            });
        }
        Ok(out)
    }

    pub async fn report_progress(
        &self,
        job_id: &str,
        status: &str,
        frame_number: Option<u32>,
        frame_status: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<RenderJobRecord, SceneForgeError> {
        crate::jobs::validate_job_state(status)?;
        self.db
            .update_job_status(job_id, status, error_message, None)
            .await?;

        if let (Some(fnum), Some(fstat)) = (frame_number, frame_status) {
            self.db
                .mark_frame_result(job_id, fnum, fstat, None, None, None, error_message)
                .await?;
        }

        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        self.emit(
            Some(&job.project_id),
            Some(&job.id),
            "render_job.progress",
            serde_json::json!({
                "status": job.status,
                "completed_frames": job.completed_frames,
                "failed_frames": job.failed_frames,
                "total_frames": job.frame_end - job.frame_start + 1
            }),
        )
        .await;
        Ok(job)
    }

    /// Store an uploaded rendered frame PNG (or EXR) and validate its SHA-256 & header.
    /// Persist the in-Blender geometric QA report for a job's shot.
    pub async fn store_qa_report(
        &self,
        job_id: &str,
        report: &serde_json::Value,
    ) -> Result<String, SceneForgeError> {
        let bytes = serde_json::to_vec_pretty(report)
            .map_err(|e| SceneForgeError::Validation(e.to_string()))?;
        if bytes.len() > 1024 * 1024 {
            return Err(SceneForgeError::Validation("QA report exceeds 1 MiB".into()));
        }
        if !report.get("findings").map(|f| f.is_array()).unwrap_or(false) {
            return Err(SceneForgeError::Validation("QA report must contain a findings array".into()));
        }
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        self.storage.ensure_project_dirs(&job.project_id).await?;
        let rel = format!(
            "projects/{}/renders/{}/qa_scene.json",
            job.project_id, job.shot_id
        );
        let abs = self.storage.resolve_safe(&rel)?;
        if let Some(parent) = abs.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        }
        self.storage.write_atomic(&abs, &bytes).await?;
        Ok(rel)
    }

    pub async fn store_rendered_frame(
        &self,
        job_id: &str,
        frame_number: u32,
        filename: &str,
        bytes: &[u8],
    ) -> Result<ArtifactRecord, SceneForgeError> {
        if bytes.len() < 64 {
            return Err(SceneForgeError::Validation(format!(
                "frame {frame_number} payload too small ({} bytes)",
                bytes.len()
            )));
        }
        // Verify PNG magic header when filename ends with .png
        if filename.to_lowercase().ends_with(".png")
            && &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        {
            return Err(SceneForgeError::Validation(format!(
                "frame {frame_number} is not a valid PNG"
            )));
        }

        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;

        self.storage.ensure_project_dirs(&job.project_id).await?;
        let rel = format!(
            "projects/{}/renders/{}/frame_{frame_number:05}.png",
            job.project_id, job.shot_id
        );
        let abs = self.storage.resolve_safe(&rel)?;
        self.storage.write_atomic(&abs, bytes).await?;

        let sha = sha256_bytes(bytes);
        let art = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            project_id: job.project_id.clone(),
            job_id: Some(job.id.clone()),
            shot_id: Some(job.shot_id.clone()),
            kind: "render_frame".into(),
            filename: filename.to_string(),
            content_type: "image/png".into(),
            sha256: sha.clone(),
            storage_path: rel.clone(),
            size_bytes: bytes.len() as u64,
            metadata: serde_json::json!({ "frame_number": frame_number }),
            created_at: Utc::now(),
        };
        self.db.insert_artifact(&art).await?;
        self.db
            .mark_frame_result(
                job_id,
                frame_number,
                "COMPLETED",
                Some(&sha),
                Some(&art.id),
                Some(&rel),
                None,
            )
            .await?;

        Ok(art)
    }

    pub async fn store_blend_project(
        &self,
        job_id: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<ArtifactRecord, SceneForgeError> {
        if !is_valid_blend_header(bytes) {
            return Err(SceneForgeError::Validation(
                "uploaded .blend file lacks a BLENDER (or zstd/gzip-compressed) magic header".into(),
            ));
        }
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;

        self.storage.ensure_project_dirs(&job.project_id).await?;
        let rel = format!("projects/{}/shots/{}.blend", job.project_id, job.shot_id);
        let abs = self.storage.resolve_safe(&rel)?;
        self.storage.write_atomic(&abs, bytes).await?;

        let sha = sha256_bytes(bytes);
        let art = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            project_id: job.project_id.clone(),
            job_id: Some(job.id.clone()),
            shot_id: Some(job.shot_id.clone()),
            kind: "blend_project".into(),
            filename: filename.to_string(),
            content_type: "application/x-blender".into(),
            sha256: sha,
            storage_path: rel,
            size_bytes: bytes.len() as u64,
            metadata: serde_json::json!({ "shot_id": job.shot_id }),
            created_at: Utc::now(),
        };
        self.db.insert_artifact(&art).await?;
        self.db
            .update_job_status(job_id, &job.status, None, Some(&art.id))
            .await?;
        Ok(art)
    }

    /// Path for streaming an upload to disk before validation (same filesystem
    /// as final storage so the final move is an atomic rename).
    pub fn upload_temp_path(&self, job_id: &str) -> Result<std::path::PathBuf, SceneForgeError> {
        Ok(self
            .storage
            .worker_job_dir(job_id)?
            .join(format!(".upload-{}.tmp", uuid::Uuid::new_v4().simple())))
    }

    /// Register an editable .blend that was already streamed to `tmp_path`
    /// (never buffered whole in memory — PRD 4.3 / 23.2).
    pub async fn store_blend_project_file(
        &self,
        job_id: &str,
        filename: &str,
        tmp_path: &std::path::Path,
    ) -> Result<ArtifactRecord, SceneForgeError> {
        use tokio::io::AsyncReadExt;
        let cleanup = |p: &std::path::Path| {
            let p = p.to_path_buf();
            async move {
                let _ = tokio::fs::remove_file(p).await;
            }
        };

        let mut head = [0u8; 16];
        let n = {
            let mut f = tokio::fs::File::open(tmp_path)
                .await
                .map_err(|e| SceneForgeError::Storage(format!("open upload: {e}")))?;
            f.read(&mut head)
                .await
                .map_err(|e| SceneForgeError::Storage(format!("read upload: {e}")))?
        };
        if !is_valid_blend_header(&head[..n]) {
            cleanup(tmp_path).await;
            return Err(SceneForgeError::Validation(
                "uploaded .blend file lacks a BLENDER (or zstd/gzip-compressed) magic header".into(),
            ));
        }
        let job = match self.db.get_render_job(job_id).await? {
            Some(j) => j,
            None => {
                cleanup(tmp_path).await;
                return Err(SceneForgeError::NotFound(format!("render job {job_id}")));
            }
        };

        self.storage.ensure_project_dirs(&job.project_id).await?;
        let rel = format!("projects/{}/shots/{}.blend", job.project_id, job.shot_id);
        let abs = self.storage.resolve_safe(&rel)?;
        let sha = sceneforge_storage::sha256_file(tmp_path).await?;
        let size = tokio::fs::metadata(tmp_path)
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?
            .len();
        if tokio::fs::rename(tmp_path, &abs).await.is_err() {
            // Cross-device fallback.
            tokio::fs::copy(tmp_path, &abs)
                .await
                .map_err(|e| SceneForgeError::Storage(format!("store blend: {e}")))?;
            cleanup(tmp_path).await;
        }

        let art = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            project_id: job.project_id.clone(),
            job_id: Some(job.id.clone()),
            shot_id: Some(job.shot_id.clone()),
            kind: "blend_project".into(),
            filename: filename.to_string(),
            content_type: "application/x-blender".into(),
            sha256: sha,
            storage_path: rel,
            size_bytes: size,
            metadata: serde_json::json!({ "shot_id": job.shot_id }),
            created_at: Utc::now(),
        };
        self.db.insert_artifact(&art).await?;
        self.db
            .update_job_status(job_id, &job.status, None, Some(&art.id))
            .await?;
        Ok(art)
    }

    pub async fn complete_job(&self, job_id: &str) -> Result<RenderJobRecord, SceneForgeError> {
        let frames = self.db.list_render_frames(job_id).await?;
        let missing: Vec<u32> = frames
            .iter()
            .filter(|f| f.status != "COMPLETED")
            .map(|f| f.frame_number)
            .collect();

        if !missing.is_empty() {
            let msg = format!("cannot complete job; missing frames: {missing:?}");
            self.db
                .update_job_status(job_id, "NEEDS_ATTENTION", Some(&msg), None)
                .await?;
            return Err(SceneForgeError::Validation(msg));
        }

        self.db
            .update_job_status(job_id, "COMPLETED", None, None)
            .await?;
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        self.emit(
            Some(&job.project_id),
            Some(&job.id),
            "render_job.completed",
            serde_json::json!({ "shot_id": job.shot_id, "completed_frames": job.completed_frames }),
        )
        .await;
        Ok(job)
    }

    pub async fn fail_job(
        &self,
        job_id: &str,
        error_message: &str,
    ) -> Result<RenderJobRecord, SceneForgeError> {
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        let next_status = if job.attempt < job.max_attempts {
            "RETRY_PENDING"
        } else {
            "FAILED"
        };
        self.db
            .update_job_status(job_id, next_status, Some(error_message), None)
            .await?;
        let updated = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        self.emit(
            Some(&updated.project_id),
            Some(&updated.id),
            "render_job.failed",
            serde_json::json!({ "status": updated.status, "error": error_message }),
        )
        .await;
        Ok(updated)
    }

    pub async fn cancel_job(&self, job_id: &str) -> Result<RenderJobRecord, SceneForgeError> {
        self.db
            .update_job_status(job_id, "CANCELLED", Some("cancelled by user"), None)
            .await?;
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        self.emit(
            Some(&job.project_id),
            Some(&job.id),
            "render_job.cancelled",
            serde_json::json!({}),
        )
        .await;
        Ok(job)
    }

    pub async fn retry_failed_frames(
        &self,
        job_id: &str,
    ) -> Result<(RenderJobRecord, Vec<u32>), SceneForgeError> {
        let frames = self.db.reset_failed_frames_for_retry(job_id).await?;
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        if !frames.is_empty() {
            let _ = self.dispatch_tx.try_send(job.id.clone());
            self.emit(
                Some(&job.project_id),
                Some(&job.id),
                "render_job.retry",
                serde_json::json!({ "pending_frames": frames }),
            )
            .await;
        }
        Ok((job, frames))
    }

    pub async fn get_job_frames(
        &self,
        job_id: &str,
    ) -> Result<Vec<RenderFrameRecord>, SceneForgeError> {
        self.db.list_render_frames(job_id).await
    }
}
