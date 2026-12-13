use axum::{
    extract::{Multipart, Path, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use sceneforge_core::SceneForgeError;
use sceneforge_render::{
    workers::{WorkerRegistrationRequest, WorkerRegistrationResponse},
    ClaimedJobPayload,
};
use sceneforge_storage::{
    artifacts::ArtifactRecord,
    database::{RenderJobRecord, WorkerRecord},
};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct HeartbeatBody {
    pub worker_id: String,
    pub current_workload: u32,
    pub disk_free_bytes: u64,
    #[serde(default = "default_online")]
    pub status: String,
}
fn default_online() -> String {
    "online".into()
}

#[derive(Deserialize)]
pub struct ClaimBody {
    pub worker_id: String,
}

#[derive(Deserialize)]
pub struct ProgressBody {
    pub status: String,
    pub frame_number: Option<u32>,
    pub frame_status: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Deserialize)]
pub struct FailBody {
    pub error_message: String,
}

pub async fn list_workers(State(state): State<AppState>) -> ApiResult<Json<Vec<WorkerRecord>>> {
    Ok(Json(state.engine.list_workers().await?))
}

pub async fn register_worker(
    State(state): State<AppState>,
    Json(body): Json<WorkerRegistrationRequest>,
) -> ApiResult<Json<WorkerRegistrationResponse>> {
    Ok(Json(state.engine.register_worker(body).await?))
}

/// A worker authenticated as `X-Worker-Id` may only act as itself.
fn ensure_same_worker(headers: &HeaderMap, body_worker_id: &str) -> Result<(), SceneForgeError> {
    if let Some(hdr) = headers.get("X-Worker-Id").and_then(|v| v.to_str().ok()) {
        if hdr != body_worker_id {
            return Err(SceneForgeError::Unauthorized(format!(
                "worker '{hdr}' cannot act on behalf of '{body_worker_id}'"
            )));
        }
    }
    Ok(())
}

pub async fn heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<HeartbeatBody>,
) -> ApiResult<Json<serde_json::Value>> {
    ensure_same_worker(&headers, &body.worker_id)?;
    let ok = state
        .engine
        .db
        .update_worker_heartbeat(
            &body.worker_id,
            body.current_workload,
            body.disk_free_bytes,
            &body.status,
        )
        .await?;
    if !ok {
        return Err(SceneForgeError::NotFound(format!("worker {}", body.worker_id)).into());
    }
    // Slide the short-lived credential forward on every authenticated heartbeat.
    sceneforge_render::workers::refresh_worker_token(&state.engine.db, &body.worker_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "token_ttl_secs": sceneforge_render::workers::WORKER_TOKEN_TTL_SECS
    })))
}

pub async fn claim_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ClaimBody>,
) -> ApiResult<Json<Option<ClaimedJobPayload>>> {
    ensure_same_worker(&headers, &body.worker_id)?;
    Ok(Json(
        state.engine.scheduler.claim_next_job(&body.worker_id).await?,
    ))
}

pub async fn report_progress(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(body): Json<ProgressBody>,
) -> ApiResult<Json<RenderJobRecord>> {
    Ok(Json(
        state
            .engine
            .scheduler
            .report_progress(
                &job_id,
                &body.status,
                body.frame_number,
                body.frame_status.as_deref(),
                body.error_message.as_deref(),
            )
            .await?,
    ))
}

pub async fn upload_qa_report(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(report): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    let rel = state.engine.scheduler.store_qa_report(&job_id, &report).await?;
    Ok(Json(serde_json::json!({ "stored": rel })))
}

pub async fn upload_frame(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<ArtifactRecord>> {
    let mut frame_number: Option<u32> = None;
    let mut filename = String::from("frame.png");
    let mut bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| SceneForgeError::Validation(format!("multipart error: {e}")))?
    {
        match field.name() {
            Some("frame_number") => {
                let txt = field
                    .text()
                    .await
                    .map_err(|e| SceneForgeError::Validation(e.to_string()))?;
                frame_number = txt.trim().parse::<u32>().ok();
            }
            Some("file") => {
                if let Some(fname) = field.file_name() {
                    filename = fname.to_string();
                }
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| SceneForgeError::Validation(e.to_string()))?;
                bytes = Some(data.to_vec());
            }
            _ => {}
        }
    }

    let fnum = frame_number
        .ok_or_else(|| SceneForgeError::Validation("missing frame_number field".into()))?;
    let data = bytes.ok_or_else(|| SceneForgeError::Validation("missing file field".into()))?;
    Ok(Json(
        state
            .engine
            .scheduler
            .store_rendered_frame(&job_id, fnum, &filename, &data)
            .await?,
    ))
}

pub async fn upload_blend(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<ArtifactRecord>> {
    use tokio::io::AsyncWriteExt;

    let mut filename = String::from("scene.blend");
    let mut tmp: Option<std::path::PathBuf> = None;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| SceneForgeError::Validation(format!("multipart error: {e}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        if let Some(fname) = field.file_name() {
            filename = fname.to_string();
        }
        let path = state.engine.scheduler.upload_temp_path(&job_id)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        }
        let mut out = tokio::fs::File::create(&path)
            .await
            .map_err(|e| SceneForgeError::Storage(format!("create upload temp: {e}")))?;
        // Stream chunk-by-chunk to disk; never hold the whole .blend in RAM.
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = out.write_all(&chunk).await {
                        let _ = tokio::fs::remove_file(&path).await;
                        return Err(SceneForgeError::Storage(format!("write upload: {e}")).into());
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(SceneForgeError::Validation(format!("upload stream: {e}")).into());
                }
            }
        }
        out.flush()
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        tmp = Some(path);
    }

    let tmp = tmp.ok_or_else(|| SceneForgeError::Validation("missing file field".into()))?;
    Ok(Json(
        state
            .engine
            .scheduler
            .store_blend_project_file(&job_id, &filename, &tmp)
            .await?,
    ))
}

pub async fn complete_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> ApiResult<Json<RenderJobRecord>> {
    Ok(Json(state.engine.scheduler.complete_job(&job_id).await?))
}

pub async fn fail_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(body): Json<FailBody>,
) -> ApiResult<Json<RenderJobRecord>> {
    Ok(Json(
        state
            .engine
            .scheduler
            .fail_job(&job_id, &body.error_message)
            .await?,
    ))
}

/// Stream one file of an asset bundle to an authenticated worker. Only files
/// listed in the bundle manifest are served (no arbitrary filesystem access).
pub async fn download_asset_file(
    State(state): State<AppState>,
    Path((asset_id, file_path)): Path<(String, String)>,
) -> ApiResult<axum::response::Response> {
    use axum::{body::Body, http::header, response::IntoResponse};

    let asset = state
        .engine
        .db
        .get_asset(&asset_id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("asset {asset_id}")))?;
    let listed = asset
        .metadata
        .get("bundle")
        .and_then(|b| b.get("files"))
        .and_then(|f| f.as_array())
        .map(|files| files.iter().any(|f| f.get("path").and_then(|p| p.as_str()) == Some(file_path.as_str())))
        .unwrap_or(false);
    if !listed {
        return Err(SceneForgeError::NotFound(format!("{file_path} is not part of bundle {asset_id}")).into());
    }
    let rel = format!("{}/{}", asset.storage_path, file_path);
    let abs = state.engine.storage.resolve_safe(&rel)?;
    let file = tokio::fs::File::open(&abs)
        .await
        .map_err(|e| SceneForgeError::Storage(format!("open {rel}: {e}")))?;
    let len = file
        .metadata()
        .await
        .map_err(|e| SceneForgeError::Storage(e.to_string()))?
        .len();
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response())
}
