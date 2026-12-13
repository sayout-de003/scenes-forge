use std::path::PathBuf;

use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;

use sceneforge_assets::procedural::GenerateCharacterRequest;
use sceneforge_core::{
    animation::MotionActionSpec,
    assets::{AssetKind, AssetLicense, AssetRecord},
    scene_ir::CharacterSpecIR,
    SceneForgeError,
};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct CharacterQuery {
    pub project_id: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateCharacterBody {
    pub project_id: Option<String>,
    #[serde(flatten)]
    pub request: GenerateCharacterRequest,
}

#[derive(Deserialize)]
pub struct AssetSearchBody {
    pub query: Option<String>,
    pub kind: Option<AssetKind>,
}

#[derive(Deserialize)]
pub struct AssetImportBody {
    pub asset_id: String,
    pub name: String,
    pub kind: AssetKind,
    pub source_path: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub license: AssetLicense,
}

#[derive(Deserialize)]
pub struct AssetGenerateBody {
    pub project_id: Option<String>,
    pub request: GenerateCharacterRequest,
}

pub async fn create_character(
    State(state): State<AppState>,
    Json(body): Json<CreateCharacterBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let (ch, asset) = state
        .engine
        .create_or_generate_character(body.project_id.as_deref(), body.request)
        .await?;
    Ok(Json(serde_json::json!({ "character": ch, "asset": asset })))
}

pub async fn list_characters(
    State(state): State<AppState>,
    Query(q): Query<CharacterQuery>,
) -> ApiResult<Json<Vec<CharacterSpecIR>>> {
    Ok(Json(
        state
            .engine
            .db
            .list_characters(q.project_id.as_deref())
            .await?,
    ))
}

pub async fn get_character(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<CharacterSpecIR>> {
    let ch = state
        .engine
        .db
        .get_character(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("character {id}")))?;
    Ok(Json(ch))
}

pub async fn patch_character(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<CharacterQuery>,
    Json(patch): Json<serde_json::Value>,
) -> ApiResult<Json<CharacterSpecIR>> {
    Ok(Json(
        state
            .engine
            .modify_character(q.project_id.as_deref(), &id, patch)
            .await?,
    ))
}

pub async fn search_assets(
    State(state): State<AppState>,
    Json(body): Json<AssetSearchBody>,
) -> ApiResult<Json<Vec<AssetRecord>>> {
    Ok(Json(
        state
            .engine
            .assets
            .search_assets(body.query.as_deref(), body.kind)
            .await?,
    ))
}

pub async fn import_asset(
    State(state): State<AppState>,
    Json(body): Json<AssetImportBody>,
) -> ApiResult<Json<AssetRecord>> {
    let path = PathBuf::from(&body.source_path);
    Ok(Json(
        state
            .engine
            .assets
            .import_file(
                &body.asset_id,
                &body.name,
                body.kind,
                &path,
                body.tags,
                body.license,
            )
            .await?,
    ))
}

pub async fn generate_asset(
    State(state): State<AppState>,
    Json(body): Json<AssetGenerateBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let (ch, asset) = state
        .engine
        .create_or_generate_character(body.project_id.as_deref(), body.request)
        .await?;
    Ok(Json(serde_json::json!({ "character": ch, "asset": asset })))
}

pub async fn get_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<AssetRecord>> {
    let asset = state
        .engine
        .assets
        .get_asset(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("asset {id}")))?;
    Ok(Json(asset))
}

pub async fn list_motion_library(
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<MotionActionSpec>>> {
    Ok(Json(state.engine.assets.motion_library()))
}
