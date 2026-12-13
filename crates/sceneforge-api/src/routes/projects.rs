use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;

use sceneforge_core::{
    project::{ExecutionMode, ProductionStage, ProductionStatus, ProjectRecord, StoryboardRecord},
    scene_ir::{ProductionDimension, RenderProfile, SceneIR, ShotSpecIR, VideoFormat},
    SceneForgeError,
};
use sceneforge_mcp::engine::{CreateProductionParams, ProductionOutcome};
use sceneforge_storage::{artifacts::ArtifactRecord, database::AuditEventRecord};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct CreateProjectBody {
    pub title: Option<String>,
    pub creative_prompt: String,
    pub execution_mode: Option<ExecutionMode>,
    pub duration_seconds: Option<u32>,
    pub render_profile: Option<RenderProfile>,
    /// landscape (16:9 YouTube) | portrait (9:16 Shorts)
    #[serde(default)]
    pub video_format: Option<VideoFormat>,
    pub dimension: Option<ProductionDimension>,
    pub scene_ir: Option<SceneIR>,
    pub auto_submit_render: Option<bool>,
}

#[derive(Deserialize)]
pub struct PatchProjectBody {
    pub title: Option<String>,
    pub scene_ir: Option<SceneIR>,
}

#[derive(Deserialize)]
pub struct StoryboardBody {
    pub screenplay_summary: String,
    pub shots: Vec<ShotSpecIR>,
}

#[derive(Deserialize)]
pub struct ApproveBody {
    pub stage: ProductionStage,
    pub approved: bool,
    #[serde(default = "default_reviewer")]
    pub reviewer: String,
    #[serde(default)]
    pub notes: String,
}
fn default_reviewer() -> String {
    "user".into()
}

#[derive(Deserialize)]
pub struct ReviseBody {
    pub scene_ir: SceneIR,
    #[serde(default = "default_true")]
    pub auto_dispatch_invalidated: bool,
}
fn default_true() -> bool {
    true
}

pub async fn create_project(
    State(state): State<AppState>,
    Json(body): Json<CreateProjectBody>,
) -> ApiResult<Json<ProductionOutcome>> {
    let out = state
        .engine
        .create_production(CreateProductionParams {
            title: body.title,
            creative_prompt: body.creative_prompt,
            execution_mode: body.execution_mode,
            duration_seconds: body.duration_seconds,
            render_profile: body.render_profile,
            dimension: body.dimension,
            video_format: body.video_format,
            scene_ir: body.scene_ir,
            auto_submit_render: body.auto_submit_render,
        })
        .await?;
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct VideoFormatBody {
    pub video_format: VideoFormat,
}

pub async fn set_video_format(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<VideoFormatBody>,
) -> ApiResult<Json<SceneIR>> {
    Ok(Json(state.engine.set_video_format(&id, body.video_format).await?))
}

pub async fn list_projects(State(state): State<AppState>) -> ApiResult<Json<Vec<ProjectRecord>>> {
    Ok(Json(state.engine.db.list_projects().await?))
}

pub async fn get_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProjectRecord>> {
    let proj = state
        .engine
        .db
        .get_project(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("project {id}")))?;
    Ok(Json(proj))
}

pub async fn patch_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchProjectBody>,
) -> ApiResult<Json<ProjectRecord>> {
    let proj = state
        .engine
        .db
        .get_project(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("project {id}")))?;
    let mut ir = body.scene_ir.or(proj.scene_ir).ok_or_else(|| {
        SceneForgeError::Validation("scene_ir required when project has none".into())
    })?;
    if let Some(t) = body.title {
        ir.project.title = t;
    }
    let updated = state
        .engine
        .db
        .update_project_scene_ir(&id, &ir, None, None)
        .await?;
    Ok(Json(updated))
}

pub async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let deleted = state.engine.db.delete_project(&id).await?;
    if !deleted {
        return Err(SceneForgeError::NotFound(format!("project {id}")).into());
    }
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub async fn plan_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProductionOutcome>> {
    let proj = state
        .engine
        .db
        .get_project(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("project {id}")))?;
    let compiled = state.engine.compile_project(&id).await?;
    let updated = state.engine.db.get_project(&id).await?.unwrap_or(proj);
    Ok(Json(ProductionOutcome {
        project: updated,
        compiled_scene: Some(compiled),
        render_jobs: vec![],
        stage_notes: "Project planned and SceneIR compiled.".into(),
    }))
}

pub async fn update_storyboard(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<StoryboardBody>,
) -> ApiResult<Json<StoryboardRecord>> {
    Ok(Json(
        state
            .engine
            .create_storyboard(&id, &body.screenplay_summary, body.shots)
            .await?,
    ))
}

pub async fn approve_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ApproveBody>,
) -> ApiResult<Json<ProjectRecord>> {
    Ok(Json(
        state
            .engine
            .approve_stage(&id, body.stage, body.approved, &body.reviewer, &body.notes)
            .await?,
    ))
}

pub async fn continue_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProductionOutcome>> {
    Ok(Json(state.engine.continue_production(&id).await?))
}

pub async fn revise_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReviseBody>,
) -> ApiResult<Json<ProductionOutcome>> {
    Ok(Json(
        state
            .engine
            .revise_production(&id, body.scene_ir, body.auto_dispatch_invalidated)
            .await?,
    ))
}

pub async fn get_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProductionStatus>> {
    Ok(Json(state.engine.get_production_status(&id).await?))
}

pub async fn list_project_artifacts(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<ArtifactRecord>>> {
    Ok(Json(state.engine.db.list_artifacts(&id, None).await?))
}

pub async fn list_project_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<AuditEventRecord>>> {
    Ok(Json(state.engine.db.list_events(Some(&id), 100).await?))
}
