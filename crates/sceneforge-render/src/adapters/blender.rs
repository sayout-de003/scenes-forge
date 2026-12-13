use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use sceneforge_compiler::{validate_scene_ir, SceneCompiler};
use sceneforge_core::{
    CompiledScene, ExportManifest, RenderError, RenderJobRef, RendererAdapter, SceneIR,
    ValidationIssue, ValidationReport,
};
use sceneforge_storage::Database;

/// Blender implementation of the renderer-independent `RendererAdapter` trait (PRD Section 28).
#[derive(Clone)]
pub struct BlenderAdapter {
    compiler: Arc<SceneCompiler>,
    db: Database,
}

impl BlenderAdapter {
    pub fn new(compiler: Arc<SceneCompiler>, db: Database) -> Self {
        Self { compiler, db }
    }
}

#[async_trait]
impl RendererAdapter for BlenderAdapter {
    async fn compile_scene(&self, scene: &SceneIR) -> Result<CompiledScene, RenderError> {
        self.compiler
            .compile(scene)
            .await
            .map_err(|e| RenderError::CompileFailed(e.to_string()))
    }

    async fn validate_scene(&self, scene: &CompiledScene) -> Result<ValidationReport, RenderError> {
        let mut issues = Vec::new();
        if scene.shots.is_empty() {
            issues.push(ValidationIssue {
                code: "EMPTY_COMPILED_SCENE".into(),
                severity: "error".into(),
                path: "$.shots".into(),
                message: "CompiledScene contains no shots".into(),
            });
        }
        for shot in &scene.shots {
            if shot.operations.is_empty() {
                issues.push(ValidationIssue {
                    code: "EMPTY_SHOT_OPS".into(),
                    severity: "error".into(),
                    path: format!("$.shots[{}]", shot.shot_id),
                    message: format!("shot '{}' has zero compiled operations", shot.shot_id),
                });
            }
        }
        if let Ok(Some(proj)) = self.db.get_project(&scene.project_id).await {
            if let Some(ref ir) = proj.scene_ir {
                let ir_rep = validate_scene_ir(ir);
                issues.extend(ir_rep.issues);
            }
        }
        let has_err = issues.iter().any(|i| i.severity == "error");
        Ok(ValidationReport {
            valid: !has_err,
            issues,
            checked_at: Utc::now(),
        })
    }

    async fn render_shot(
        &self,
        scene: &CompiledScene,
        shot_id: &str,
    ) -> Result<RenderJobRef, RenderError> {
        let shot = scene
            .shots
            .iter()
            .find(|s| s.shot_id == shot_id)
            .ok_or_else(|| RenderError::ValidationFailed(format!("shot '{shot_id}' not found")))?;

        let jobs = self
            .db
            .list_render_jobs(Some(&scene.project_id))
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;
        if let Some(existing) = jobs
            .into_iter()
            .find(|j| j.shot_id == shot_id && j.compiled_scene_hash == shot.dependency_hash)
        {
            return Ok(RenderJobRef {
                job_id: existing.id,
                project_id: existing.project_id,
                shot_id: existing.shot_id,
                status: existing.status,
                frame_start: existing.frame_start,
                frame_end: existing.frame_end,
            });
        }

        Err(RenderError::ExecutionFailed(
            "submit shot render jobs via RenderScheduler so workers execute it".into(),
        ))
    }

    async fn export_project(
        &self,
        scene: &CompiledScene,
    ) -> Result<ExportManifest, RenderError> {
        let artifacts = self
            .db
            .list_artifacts(&scene.project_id, None)
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;

        let mut blend_files = Vec::new();
        let mut video_paths = Vec::new();
        let mut frame_count = 0usize;
        let mut asset_hashes = Vec::new();
        let mut scene_ir_path = String::new();

        for art in artifacts {
            asset_hashes.push(art.sha256.clone());
            match art.kind.as_str() {
                "blend_project" => blend_files.push(art.storage_path),
                "final_video" => video_paths.push(art.storage_path),
                "render_frame" => frame_count += 1,
                "scene_ir" => scene_ir_path = art.storage_path,
                _ => {}
            }
        }

        Ok(ExportManifest {
            project_id: scene.project_id.clone(),
            exported_at: Utc::now(),
            blend_files,
            scene_ir_path,
            video_paths,
            frame_count,
            asset_hashes,
        })
    }
}
