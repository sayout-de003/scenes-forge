use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;

use sceneforge_compiler::validate_scene_ir;
use sceneforge_core::{scene_ir::SceneIR, CompiledScene, SceneForgeError, ValidationReport};

use crate::{error::ApiResult, state::AppState};

#[derive(Deserialize)]
pub struct SceneCompileOrValidateBody {
    pub project_id: Option<String>,
    pub scene_ir: Option<SceneIR>,
}

pub async fn compile_scene(
    State(state): State<AppState>,
    Json(body): Json<SceneCompileOrValidateBody>,
) -> ApiResult<Json<CompiledScene>> {
    if let Some(ir) = body.scene_ir {
        return Ok(Json(state.engine.compiler.compile(&ir).await?));
    }
    let pid = body.project_id.ok_or_else(|| {
        SceneForgeError::Validation("either project_id or scene_ir must be supplied".into())
    })?;
    Ok(Json(state.engine.compile_project(&pid).await?))
}

pub async fn validate_scene(
    State(state): State<AppState>,
    Json(body): Json<SceneCompileOrValidateBody>,
) -> ApiResult<Json<ValidationReport>> {
    if let Some(ir) = body.scene_ir {
        return Ok(Json(validate_scene_ir(&ir)));
    }
    let pid = body.project_id.ok_or_else(|| {
        SceneForgeError::Validation("either project_id or scene_ir must be supplied".into())
    })?;
    Ok(Json(state.engine.validate_project(&pid).await?))
}

pub async fn get_scene(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<SceneIR>> {
    let proj = state
        .engine
        .db
        .get_project(&id)
        .await?
        .ok_or_else(|| SceneForgeError::NotFound(format!("project {id}")))?;
    let ir = proj
        .scene_ir
        .ok_or_else(|| SceneForgeError::NotFound(format!("scene for project {id}")))?;
    Ok(Json(ir))
}

pub async fn patch_scene(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(ir): Json<SceneIR>,
) -> ApiResult<Json<SceneIR>> {
    let updated = state
        .engine
        .db
        .update_project_scene_ir(&id, &ir, None, None)
        .await?;
    Ok(Json(updated.scene_ir.unwrap_or(ir)))
}
