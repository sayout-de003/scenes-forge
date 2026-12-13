//! REST endpoints for real assets, rigged characters, dialogue and photoreal dressing.

use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;

use sceneforge_assets::sources::{ImportLicense, PolyHavenHit, PolyHavenType};
use sceneforge_core::{
    assets::{AssetKind, AssetRecord},
    scene_ir::{CharacterModelIR, DialogueLineIR, RenderProfile, SceneIR},
};
use sceneforge_mcp::realism::{DialogueReport, RealismReport};
use sceneforge_media::voice::{voice_tools_status, VoiceToolsStatus};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct PolyHavenSearchBody {
    pub asset_type: PolyHavenType,
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn polyhaven_search(
    State(state): State<AppState>,
    Json(b): Json<PolyHavenSearchBody>,
) -> ApiResult<Json<Vec<PolyHavenHit>>> {
    Ok(Json(state.engine.search_polyhaven(b.asset_type, &b.query, b.limit.unwrap_or(12)).await?))
}

#[derive(Deserialize)]
pub struct PolyHavenImportBody {
    pub asset_type: PolyHavenType,
    pub id: String,
    #[serde(default)]
    pub resolution: Option<String>,
}

pub async fn polyhaven_import(
    State(state): State<AppState>,
    Json(b): Json<PolyHavenImportBody>,
) -> ApiResult<Json<AssetRecord>> {
    Ok(Json(
        state
            .engine
            .import_polyhaven(b.asset_type, &b.id, b.resolution.as_deref().unwrap_or("2k"))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct ImportUrlBody {
    pub name: String,
    pub kind: AssetKind,
    pub urls: Vec<String>,
    pub license: ImportLicense,
    #[serde(default)]
    pub tags: Vec<String>,
}

pub async fn import_url(
    State(state): State<AppState>,
    Json(b): Json<ImportUrlBody>,
) -> ApiResult<Json<AssetRecord>> {
    Ok(Json(state.engine.import_urls(&b.name, b.kind, &b.urls, b.license, b.tags).await?))
}

#[derive(Deserialize)]
pub struct ImportUploadedBody {
    pub name: String,
    pub kind: AssetKind,
    pub files: Vec<String>,
    pub license: ImportLicense,
    #[serde(default)]
    pub tags: Vec<String>,
}

pub async fn import_uploaded(
    State(state): State<AppState>,
    Json(b): Json<ImportUploadedBody>,
) -> ApiResult<Json<AssetRecord>> {
    Ok(Json(state.engine.import_uploaded_files(&b.name, b.kind, &b.files, b.license, b.tags).await?))
}

pub async fn assign_model(
    State(state): State<AppState>,
    Path((project_id, character_id)): Path<(String, String)>,
    Json(model): Json<CharacterModelIR>,
) -> ApiResult<Json<SceneIR>> {
    Ok(Json(state.engine.assign_character_model(&project_id, &character_id, model).await?))
}

pub async fn add_dialogue(
    State(state): State<AppState>,
    Path((project_id, shot_id)): Path<(String, String)>,
    Json(line): Json<DialogueLineIR>,
) -> ApiResult<Json<SceneIR>> {
    Ok(Json(state.engine.add_dialogue(&project_id, &shot_id, line).await?))
}

#[derive(Deserialize, Default)]
pub struct PrepareDialogueBody {
    #[serde(default)]
    pub shot_id: Option<String>,
    #[serde(default)]
    pub force: bool,
}

pub async fn prepare_dialogue(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    body: Option<Json<PrepareDialogueBody>>,
) -> ApiResult<Json<DialogueReport>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    Ok(Json(state.engine.prepare_dialogue(&project_id, b.shot_id.as_deref(), b.force).await?))
}

#[derive(Deserialize, Default)]
pub struct EnhanceBody {
    #[serde(default)]
    pub render_profile: Option<RenderProfile>,
    #[serde(default)]
    pub scatter_density: Option<f32>,
    #[serde(default)]
    pub include_models: Option<bool>,
}

pub async fn enhance_realism(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    body: Option<Json<EnhanceBody>>,
) -> ApiResult<Json<RealismReport>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    Ok(Json(
        state
            .engine
            .enhance_production_realism(
                &project_id,
                b.render_profile,
                b.scatter_density.unwrap_or(1.0),
                b.include_models.unwrap_or(true),
            )
            .await?,
    ))
}

pub async fn voice_status() -> Json<VoiceToolsStatus> {
    Json(voice_tools_status().await)
}

pub async fn inspect(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<sceneforge_core::project::QaFinding>>> {
    Ok(Json(state.engine.inspect_render_artifacts(&project_id, None).await?))
}
