use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderValue},
    response::Response,
    Json,
};
use serde::Deserialize;
use tokio_util::io::ReaderStream;

use sceneforge_core::SceneForgeError;
use sceneforge_media::ExportResult;
use sceneforge_storage::artifacts::ArtifactRecord;

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct ExportRequestBody {
    pub project_id: String,
    #[serde(default = "default_mp4")]
    pub format: String,
}
fn default_mp4() -> String {
    "mp4".into()
}

pub async fn create_export(
    State(state): State<AppState>,
    Json(body): Json<ExportRequestBody>,
) -> ApiResult<Json<ExportResult>> {
    Ok(Json(
        state
            .engine
            .assemble_video(&body.project_id, &body.format)
            .await?,
    ))
}

pub async fn get_export(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ArtifactRecord>> {
    let art = state
        .engine
        .db
        .get_artifact(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("export/artifact {id}")))?;
    Ok(Json(art))
}

/// Stream any artifact/export without loading the file into RAM (PRD Section 4.3).
pub async fn download_artifact(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let art = state
        .engine
        .db
        .get_artifact(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("artifact {id}")))?;
    let abs = state.engine.storage.resolve_safe(&art.storage_path)?;
    let file = tokio::fs::File::open(&abs)
        .await
        .map_err(|e| SceneForgeError::Storage(format!("open {}: {e}", abs.display())))?;
    let stream = ReaderStream::new(file);
    let body = Body::from_stream(stream);

    let mut resp = Response::new(body);
    let ct = HeaderValue::from_str(&art.content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    if let Ok(disp) = HeaderValue::from_str(&format!("inline; filename=\"{}\"", art.filename)) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
    }
    Ok(resp)
}
