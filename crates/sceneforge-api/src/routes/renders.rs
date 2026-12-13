use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;

use sceneforge_core::SceneForgeError;
use sceneforge_storage::database::{RenderFrameRecord, RenderJobRecord};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct SubmitRenderBody {
    pub project_id: String,
    pub shot_id: Option<String>,
}

#[derive(Deserialize)]
pub struct ListRendersQuery {
    pub project_id: Option<String>,
}

pub async fn submit_render(
    State(state): State<AppState>,
    Json(body): Json<SubmitRenderBody>,
) -> ApiResult<Json<Vec<RenderJobRecord>>> {
    let compiled = state.engine.compile_project(&body.project_id).await?;
    let mut jobs = Vec::new();
    if let Some(shot_id) = body.shot_id {
        jobs.push(
            state
                .engine
                .scheduler
                .submit_shot_job(&compiled, &shot_id)
                .await?,
        );
    } else {
        for shot in &compiled.shots {
            jobs.push(
                state
                    .engine
                    .scheduler
                    .submit_shot_job(&compiled, &shot.shot_id)
                    .await?,
            );
        }
    }
    Ok(Json(jobs))
}

pub async fn list_renders(
    State(state): State<AppState>,
    Query(q): Query<ListRendersQuery>,
) -> ApiResult<Json<Vec<RenderJobRecord>>> {
    Ok(Json(
        state
            .engine
            .db
            .list_render_jobs(q.project_id.as_deref())
            .await?,
    ))
}

pub async fn get_render(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RenderJobRecord>> {
    let job = state
        .engine
        .db
        .get_render_job(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("render job {id}")))?;
    Ok(Json(job))
}

pub async fn cancel_render(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RenderJobRecord>> {
    Ok(Json(state.engine.scheduler.cancel_job(&id).await?))
}

pub async fn retry_render(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let (job, frames) = state.engine.retry_failed_frames(&id).await?;
    Ok(Json(serde_json::json!({ "job": job, "retried_frames": frames })))
}

pub async fn get_render_frames(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<RenderFrameRecord>>> {
    Ok(Json(state.engine.scheduler.get_job_frames(&id).await?))
}
