use std::sync::Arc;

use rmcp::{
    handler::server::{
        router::tool::ToolRouter,
        wrapper::{Json, Parameters},
    },
    model::{
        ErrorData, GetPromptRequestParams, GetPromptResponse, GetPromptResult, Implementation,
        ListPromptsResult, ListResourcesResult, PaginatedRequestParams, Prompt, PromptMessage,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, Role, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router, RoleServer, ServerHandler,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use sceneforge_assets::procedural::GenerateCharacterRequest;
use sceneforge_assets::sources::{ImportLicense, PolyHavenHit, PolyHavenType};
use sceneforge_core::{
    assets::{AssetKind, AssetManifest, AssetRecord},
    project::{
        ExecutionMode, ProductionStage, ProductionStatus, ProjectRecord, QaFinding,
        StoryboardRecord,
    },
    scene_ir::{
        AudioTrackIR, CameraSpecIR, CharacterModelIR, CharacterSpecIR, DialogueLineIR,
        EnvironmentSpecIR, LightingSpecIR, ModelRefIR, ProductionDimension, RenderProfile, SceneIR,
        ShotAnimationIR, ShotSpecIR, VfxSpecIR, VideoFormat,
    },
    CompiledScene, SceneForgeError, ValidationReport,
};
use sceneforge_media::ExportResult;
use sceneforge_render::workers::WorkerRegistrationRequest;
use sceneforge_storage::{
    artifacts::ArtifactRecord,
    database::{RenderFrameRecord, RenderJobRecord, WorkerRecord},
};

use crate::engine::{CreateProductionParams, ProductionEngine, ProductionOutcome};

fn to_mcp_err(err: SceneForgeError) -> ErrorData {
    match err {
        SceneForgeError::Validation(msg) | SceneForgeError::NotFound(msg) => {
            ErrorData::invalid_params(msg, None)
        }
        other => ErrorData::internal_error(other.to_string(), None),
    }
}

#[derive(Clone)]
pub struct SceneForgeMcp {
    engine: Arc<ProductionEngine>,
    tool_router: ToolRouter<Self>,
}

impl SceneForgeMcp {
    pub fn new(engine: Arc<ProductionEngine>) -> Self {
        Self {
            engine,
            tool_router: Self::tool_router(),
        }
    }
}

// -------------------------------------------------------------------------
// Explicit Tool Input/Output Schemas (PRD Section 7.4)
// -------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateProductionInput {
    pub creative_prompt: String,
    pub title: Option<String>,
    pub execution_mode: Option<ExecutionMode>,
    pub duration_seconds: Option<u32>,
    pub render_profile: Option<RenderProfile>,
    pub dimension: Option<ProductionDimension>,
    /// Frame format chosen by the user: "landscape" (16:9 YouTube, 1920x1080, default)
    /// or "portrait" (9:16 YouTube Shorts / Reels, 1080x1920).
    #[serde(default)]
    pub video_format: Option<VideoFormat>,
    pub scene_ir: Option<SceneIR>,
    pub auto_submit_render: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetVideoFormatInput {
    pub project_id: String,
    /// "landscape" (16:9 YouTube) or "portrait" (9:16 Shorts)
    pub video_format: VideoFormat,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProjectIdInput {
    pub project_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReviseProductionInput {
    pub project_id: String,
    pub scene_ir: SceneIR,
    #[serde(default = "default_true")]
    pub auto_dispatch_invalidated: bool,
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ApproveStageInput {
    pub project_id: String,
    pub stage: ProductionStage,
    pub approved: bool,
    #[serde(default = "default_reviewer")]
    pub reviewer: String,
    #[serde(default)]
    pub notes: String,
}
fn default_reviewer() -> String {
    "ai_controller".into()
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportProductionInput {
    pub project_id: String,
    #[serde(default = "default_mp4")]
    pub format: String,
}
fn default_mp4() -> String {
    "mp4".into()
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateStoryboardInput {
    pub project_id: String,
    pub screenplay_summary: String,
    pub shots: Vec<ShotSpecIR>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CharacterInput {
    pub project_id: Option<String>,
    pub id: String,
    pub name: String,
    pub archetype: String,
    pub height_meters: Option<f32>,
    pub scale: Option<f32>,
    pub skin_color: Option<[f32; 4]>,
    pub primary_outfit_color: Option<[f32; 4]>,
    pub accent_color: Option<[f32; 4]>,
    pub outfit_style: Option<String>,
    pub accessories: Option<Vec<String>>,
    pub emission_strength: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ModifyCharacterInput {
    pub project_id: Option<String>,
    pub character_id: String,
    pub patch: serde_json::Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchAssetsInput {
    pub query: Option<String>,
    pub kind: Option<AssetKind>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateEnvironmentInput {
    pub project_id: String,
    pub environment: EnvironmentSpecIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GenerateAnimationInput {
    pub project_id: String,
    pub shot_id: String,
    pub animation: ShotAnimationIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CameraSequenceInput {
    pub project_id: String,
    pub shot_id: String,
    pub camera: CameraSpecIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConfigureLightingInput {
    pub project_id: String,
    pub shot_id: String,
    pub lighting: LightingSpecIR,
}

// ---------------------------------------------------------------------------
// Realism: assets, rigged characters, dialogue, photoreal dressing
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchPolyHavenInput {
    /// hdris | textures | models
    pub asset_type: PolyHavenType,
    /// Keywords, e.g. "forest sunset", "mossy rock", "pine tree".
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PolyHavenSearchResult {
    pub hits: Vec<PolyHavenHit>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportPolyHavenInput {
    pub asset_type: PolyHavenType,
    pub id: String,
    /// 1k | 2k | 4k | 8k (default 2k)
    #[serde(default)]
    pub resolution: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportUrlsInput {
    pub name: String,
    pub kind: AssetKind,
    /// Direct http(s) file URLs (GLB/GLTF/FBX/BLEND/OBJ/USD, HDR/EXR, PNG/JPG, WAV/MP3...).
    pub urls: Vec<String>,
    /// Licence declaration is mandatory; it is recorded in the provenance manifest.
    pub license: ImportLicense,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportUploadedInput {
    pub name: String,
    pub kind: AssetKind,
    /// Paths relative to `<storage>/uploads/` on the server.
    pub files: Vec<String>,
    pub license: ImportLicense,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AssignCharacterModelInput {
    pub project_id: String,
    pub character_id: String,
    pub model: CharacterModelIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddDialogueInput {
    pub project_id: String,
    pub shot_id: String,
    pub line: DialogueLineIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrepareDialogueInput {
    pub project_id: String,
    #[serde(default)]
    pub shot_id: Option<String>,
    /// Re-synthesize lines that already have audio.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EnhanceRealismInput {
    pub project_id: String,
    /// Optionally switch to path-traced quality (standard | cinematic).
    #[serde(default)]
    pub render_profile: Option<RenderProfile>,
    /// Multiplier on scatter counts (0 disables scatter, default 1).
    #[serde(default)]
    pub scatter_density: Option<f32>,
    /// Import scan-quality scatter models (trees, rocks, plants). Default true.
    #[serde(default)]
    pub include_models: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct VoiceStatusResult {
    pub tools: sceneforge_media::voice::VoiceToolsStatus,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GenerateVfxInput {
    pub project_id: String,
    pub shot_id: String,
    pub vfx: VfxSpecIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShotActionInput {
    pub project_id: String,
    pub shot_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InspectRenderInput {
    pub project_id: String,
    pub shot_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RegisterWorkerInput {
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

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JobIdInput {
    pub job_id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CharacterResult {
    pub character: CharacterSpecIR,
    pub asset: AssetRecord,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AssetListResult {
    pub assets: Vec<AssetRecord>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkersResult {
    pub workers: Vec<WorkerRecord>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct JobStatusResult {
    pub job: RenderJobRecord,
    pub frames: Vec<RenderFrameRecord>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RetryFramesResult {
    pub job: RenderJobRecord,
    pub retried_frames: Vec<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ArtifactsResult {
    pub artifacts: Vec<ArtifactRecord>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct QaFindingsResult {
    pub findings: Vec<QaFinding>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProjectResourcesResult {
    pub project: ProjectRecord,
    pub artifacts: Vec<ArtifactRecord>,
    pub asset_manifest: AssetManifest,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkerRegisteredResult {
    pub worker: WorkerRecord,
    pub worker_token: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AssignEnvironmentSceneInput {
    pub project_id: String,
    pub environment_id: String,
    pub scene_model: ModelRefIR,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddAudioTrackInput {
    pub project_id: String,
    pub track: AudioTrackIR,
    #[serde(default)]
    pub replace_existing: bool,
}

// -------------------------------------------------------------------------
// MCP Tools (PRD Sections 7.1, 7.2, 7.3)
// -------------------------------------------------------------------------

#[tool_router]
impl SceneForgeMcp {
    // --- 7.1 High-level tools ---

    #[tool(name = "create_production", description = "Create a complete animated production from a creative idea, compile SceneIR, and optionally submit render jobs")]
    async fn create_production(
        &self,
        Parameters(p): Parameters<CreateProductionInput>,
    ) -> Result<Json<ProductionOutcome>, ErrorData> {
        let out = self
            .engine
            .create_production(CreateProductionParams {
                title: p.title,
                creative_prompt: p.creative_prompt,
                execution_mode: p.execution_mode,
                duration_seconds: p.duration_seconds,
                render_profile: p.render_profile,
                dimension: p.dimension,
                video_format: p.video_format,
                scene_ir: p.scene_ir,
                auto_submit_render: p.auto_submit_render,
            })
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(out))
    }

    #[tool(name = "continue_production", description = "Resume and dispatch remaining shots of an existing production")]
    async fn continue_production(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ProductionOutcome>, ErrorData> {
        let out = self
            .engine
            .continue_production(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(out))
    }

    #[tool(name = "revise_production", description = "Revise SceneIR of an existing production and incrementally recompile only affected shots")]
    async fn revise_production(
        &self,
        Parameters(p): Parameters<ReviseProductionInput>,
    ) -> Result<Json<ProductionOutcome>, ErrorData> {
        let out = self
            .engine
            .revise_production(&p.project_id, p.scene_ir, p.auto_dispatch_invalidated)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(out))
    }

    #[tool(name = "get_production_status", description = "Retrieve real production progress, compiled shots, worker count, and render job completion")]
    async fn get_production_status(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ProductionStatus>, ErrorData> {
        let status = self
            .engine
            .get_production_status(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(status))
    }

    #[tool(name = "approve_production_stage", description = "Approve or request revisions on a production stage in supervised/review-first mode")]
    async fn approve_production_stage(
        &self,
        Parameters(p): Parameters<ApproveStageInput>,
    ) -> Result<Json<ProjectRecord>, ErrorData> {
        let proj = self
            .engine
            .approve_stage(&p.project_id, p.stage, p.approved, &p.reviewer, &p.notes)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(proj))
    }

    #[tool(name = "cancel_production", description = "Cancel an active production and all non-completed render jobs")]
    async fn cancel_production(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ProjectRecord>, ErrorData> {
        let proj = self
            .engine
            .cancel_production(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(proj))
    }

    #[tool(name = "export_production", description = "Assemble rendered frames, audio, subtitles, SceneIR, and manifest into final video deliverables")]
    async fn export_production(
        &self,
        Parameters(p): Parameters<ExportProductionInput>,
    ) -> Result<Json<ExportResult>, ErrorData> {
        let res = self
            .engine
            .assemble_video(&p.project_id, &p.format)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(res))
    }

    // --- 7.2 Specialist tools ---

    #[tool(name = "create_storyboard", description = "Generate or update structured shot-by-shot storyboard for a project")]
    async fn create_storyboard(
        &self,
        Parameters(p): Parameters<CreateStoryboardInput>,
    ) -> Result<Json<StoryboardRecord>, ErrorData> {
        let sb = self
            .engine
            .create_storyboard(&p.project_id, &p.screenplay_summary, p.shots)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(sb))
    }

    #[tool(name = "create_character", description = "Create and persist a character identity specification")]
    async fn create_character(
        &self,
        Parameters(p): Parameters<CharacterInput>,
    ) -> Result<Json<CharacterResult>, ErrorData> {
        let (character, asset) = self
            .engine
            .create_or_generate_character(
                p.project_id.as_deref(),
                GenerateCharacterRequest {
                    id: p.id,
                    name: p.name,
                    archetype: p.archetype,
                    height_meters: p.height_meters,
                    scale: p.scale,
                    skin_color: p.skin_color,
                    primary_outfit_color: p.primary_outfit_color,
                    accent_color: p.accent_color,
                    outfit_style: p.outfit_style,
                    accessories: p.accessories,
                    emission_strength: p.emission_strength,
                },
            )
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(CharacterResult { character, asset }))
    }

    #[tool(name = "search_character_library", description = "Search reusable character assets in the SceneForge library")]
    async fn search_character_library(
        &self,
        Parameters(p): Parameters<SearchAssetsInput>,
    ) -> Result<Json<AssetListResult>, ErrorData> {
        let assets = self
            .engine
            .assets
            .search_assets(p.query.as_deref(), Some(AssetKind::Character))
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(AssetListResult { assets }))
    }

    #[tool(name = "generate_character", description = "Generate procedural character assets and register versioned identity")]
    async fn generate_character(
        &self,
        Parameters(p): Parameters<CharacterInput>,
    ) -> Result<Json<CharacterResult>, ErrorData> {
        let (character, asset) = self
            .engine
            .create_or_generate_character(
                p.project_id.as_deref(),
                GenerateCharacterRequest {
                    id: p.id,
                    name: p.name,
                    archetype: p.archetype,
                    height_meters: p.height_meters,
                    scale: p.scale,
                    skin_color: p.skin_color,
                    primary_outfit_color: p.primary_outfit_color,
                    accent_color: p.accent_color,
                    outfit_style: p.outfit_style,
                    accessories: p.accessories,
                    emission_strength: p.emission_strength,
                },
            )
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(CharacterResult { character, asset }))
    }

    #[tool(name = "modify_character", description = "Modify an existing character's outfit, colors, accessories, or default expression without overwriting prior versions")]
    async fn modify_character(
        &self,
        Parameters(p): Parameters<ModifyCharacterInput>,
    ) -> Result<Json<CharacterSpecIR>, ErrorData> {
        let updated = self
            .engine
            .modify_character(p.project_id.as_deref(), &p.character_id, p.patch)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(updated))
    }

    #[tool(name = "create_environment", description = "Construct or update a deterministic environment specification in a project")]
    async fn create_environment(
        &self,
        Parameters(p): Parameters<CreateEnvironmentInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .upsert_environment(&p.project_id, p.environment)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "search_assets", description = "Search reusable assets across characters, environments, props, materials, animations, and VFX")]
    async fn search_assets(
        &self,
        Parameters(p): Parameters<SearchAssetsInput>,
    ) -> Result<Json<AssetListResult>, ErrorData> {
        let assets = self
            .engine
            .assets
            .search_assets(p.query.as_deref(), p.kind)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(AssetListResult { assets }))
    }

    #[tool(name = "generate_animation", description = "Attach a procedural or library animation sequence to a shot")]
    async fn generate_animation(
        &self,
        Parameters(p): Parameters<GenerateAnimationInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .add_shot_animation(&p.project_id, &p.shot_id, p.animation)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "create_camera_sequence", description = "Configure cinematography, framing, lens, and camera movement for a shot")]
    async fn create_camera_sequence(
        &self,
        Parameters(p): Parameters<CameraSequenceInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .configure_shot_camera(&p.project_id, &p.shot_id, p.camera)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "configure_lighting", description = "Configure lighting preset and atmospheric parameters for a shot")]
    async fn configure_lighting(
        &self,
        Parameters(p): Parameters<ConfigureLightingInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .configure_shot_lighting(&p.project_id, &p.shot_id, p.lighting)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "generate_vfx", description = "Add parameterized visual effects (particles, fog, sparks, energy, rain, etc.) to a shot")]
    async fn generate_vfx(
        &self,
        Parameters(p): Parameters<GenerateVfxInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .add_shot_vfx(&p.project_id, &p.shot_id, p.vfx)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "compile_scene", description = "Incrementally compile SceneIR into validated typed renderer operations")]
    async fn compile_scene(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<CompiledScene>, ErrorData> {
        let compiled = self
            .engine
            .compile_project(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(compiled))
    }

    #[tool(name = "validate_scene", description = "Validate SceneIR against JSON Schema and semantic production checks")]
    async fn validate_scene(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ValidationReport>, ErrorData> {
        let rep = self
            .engine
            .validate_project(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(rep))
    }

    #[tool(name = "render_shot", description = "Compile and submit a render job for a specific shot to connected remote workers")]
    async fn render_shot(
        &self,
        Parameters(p): Parameters<ShotActionInput>,
    ) -> Result<Json<RenderJobRecord>, ErrorData> {
        let job = self
            .engine
            .render_shot(&p.project_id, &p.shot_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(job))
    }

    #[tool(name = "inspect_render", description = "Inspect rendered frame verification status and retrieve artifact paths for visual review")]
    async fn inspect_render(
        &self,
        Parameters(p): Parameters<InspectRenderInput>,
    ) -> Result<Json<QaFindingsResult>, ErrorData> {
        let findings = self
            .engine
            .inspect_render_artifacts(&p.project_id, p.shot_id.as_deref())
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(QaFindingsResult { findings }))
    }

    #[tool(name = "assemble_video", description = "Assemble rendered shot frames, audio, and subtitles via FFmpeg into final MP4/MOV")]
    async fn assemble_video(
        &self,
        Parameters(p): Parameters<ExportProductionInput>,
    ) -> Result<Json<ExportResult>, ErrorData> {
        let res = self
            .engine
            .assemble_video(&p.project_id, &p.format)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(res))
    }

    // --- 7.3 Infrastructure tools ---

    #[tool(name = "register_render_worker", description = "Register a remote rendering worker node and issue an authentication token")]
    async fn register_render_worker(
        &self,
        Parameters(p): Parameters<RegisterWorkerInput>,
    ) -> Result<Json<WorkerRegisteredResult>, ErrorData> {
        let resp = self
            .engine
            .register_worker(WorkerRegistrationRequest {
                worker_id: p.worker_id,
                name: p.name,
                cpu_info: p.cpu_info,
                ram_bytes: p.ram_bytes,
                gpu_info: p.gpu_info,
                blender_version: p.blender_version,
                render_engines: p.render_engines,
                disk_free_bytes: p.disk_free_bytes,
                os_name: p.os_name,
                supported_formats: p.supported_formats,
            })
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(WorkerRegisteredResult {
            worker: resp.worker,
            worker_token: resp.worker_token,
        }))
    }

    #[tool(name = "get_worker_status", description = "List connected remote render workers, hardware specs, and live workload")]
    async fn get_worker_status(&self) -> Result<Json<WorkersResult>, ErrorData> {
        let workers = self.engine.list_workers().await.map_err(to_mcp_err)?;
        Ok(Json(WorkersResult { workers }))
    }

    #[tool(name = "submit_render_job", description = "Submit a render job for a shot in a project")]
    async fn submit_render_job(
        &self,
        Parameters(p): Parameters<ShotActionInput>,
    ) -> Result<Json<RenderJobRecord>, ErrorData> {
        let job = self
            .engine
            .render_shot(&p.project_id, &p.shot_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(job))
    }

    #[tool(name = "get_render_job_status", description = "Get detailed render job progress including per-frame completion status")]
    async fn get_render_job_status(
        &self,
        Parameters(JobIdInput { job_id }): Parameters<JobIdInput>,
    ) -> Result<Json<JobStatusResult>, ErrorData> {
        let (job, frames) = self
            .engine
            .get_job_status(&job_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(JobStatusResult { job, frames }))
    }

    #[tool(name = "retry_failed_frames", description = "Retry only failed or missing frames of a render job without re-rendering completed frames")]
    async fn retry_failed_frames(
        &self,
        Parameters(JobIdInput { job_id }): Parameters<JobIdInput>,
    ) -> Result<Json<RetryFramesResult>, ErrorData> {
        let (job, retried_frames) = self
            .engine
            .retry_failed_frames(&job_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(RetryFramesResult {
            job,
            retried_frames,
        }))
    }

    #[tool(name = "retrieve_render_artifacts", description = "Retrieve artifact references (frames, .blend, MP4, SceneIR, manifest) for a project")]
    async fn retrieve_render_artifacts(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ArtifactsResult>, ErrorData> {
        let artifacts = self
            .engine
            .db
            .list_artifacts(&project_id, None)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ArtifactsResult { artifacts }))
    }

    #[tool(name = "get_asset_manifest", description = "Retrieve the asset provenance and license manifest for a project")]
    async fn get_asset_manifest(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<AssetManifest>, ErrorData> {
        let (_, _, manifest) = self
            .engine
            .get_project_resources(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(manifest))
    }

    #[tool(name = "set_video_format", description = "Switch a production between 16:9 landscape (YouTube) and 9:16 portrait (YouTube Shorts); cameras and 2D layouts reframe automatically and all shots re-render")]
    async fn set_video_format(
        &self,
        Parameters(p): Parameters<SetVideoFormatInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .set_video_format(&p.project_id, p.video_format)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "search_polyhaven_assets", description = "Search Poly Haven (CC0) for photoreal HDRIs, PBR texture sets and scanned 3D models")]
    async fn search_polyhaven_assets(
        &self,
        Parameters(p): Parameters<SearchPolyHavenInput>,
    ) -> Result<Json<PolyHavenSearchResult>, ErrorData> {
        let hits = self
            .engine
            .search_polyhaven(p.asset_type, &p.query, p.limit.unwrap_or(10))
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(PolyHavenSearchResult { hits }))
    }

    #[tool(name = "import_polyhaven_asset", description = "Download a Poly Haven HDRI, texture set or model into a verified, content-addressed asset bundle that workers fetch automatically")]
    async fn import_polyhaven_asset(
        &self,
        Parameters(p): Parameters<ImportPolyHavenInput>,
    ) -> Result<Json<AssetRecord>, ErrorData> {
        let a = self
            .engine
            .import_polyhaven(p.asset_type, &p.id, p.resolution.as_deref().unwrap_or("2k"))
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(a))
    }

    #[tool(name = "import_asset_from_url", description = "Import professional assets (rigged characters, mocap clips, models, HDRIs, audio) from direct URLs with a mandatory licence declaration")]
    async fn import_asset_from_url(
        &self,
        Parameters(p): Parameters<ImportUrlsInput>,
    ) -> Result<Json<AssetRecord>, ErrorData> {
        let a = self
            .engine
            .import_urls(&p.name, p.kind, &p.urls, p.license, p.tags)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(a))
    }

    #[tool(name = "import_uploaded_asset_files", description = "Register files the user copied into the server's storage/uploads/ folder (e.g. a Character Creator or Mixamo FBX) as a licensed asset bundle")]
    async fn import_uploaded_asset_files(
        &self,
        Parameters(p): Parameters<ImportUploadedInput>,
    ) -> Result<Json<AssetRecord>, ErrorData> {
        let a = self
            .engine
            .import_uploaded_files(&p.name, p.kind, &p.files, p.license, p.tags)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(a))
    }

    #[tool(name = "assign_character_model", description = "Replace a character's procedural stand-in with an imported rigged model (auto-detects Mixamo/Rigify/Unreal/CC/MPFB/VRM bones and ARKit/viseme facial shape keys)")]
    async fn assign_character_model(
        &self,
        Parameters(p): Parameters<AssignCharacterModelInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .assign_character_model(&p.project_id, &p.character_id, p.model)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "assign_environment_scene", description = "Replace an environment's procedural ground/trees with a full imported external 3D scene/environment model (GLB/glTF/FBX/BLEND/USD)")]
    async fn assign_environment_scene(
        &self,
        Parameters(p): Parameters<AssignEnvironmentSceneInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .assign_environment_scene(&p.project_id, &p.environment_id, p.scene_model)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "add_audio_track", description = "Attach an imported audio bundle (music, ambience, SFX WAV/MP3/OGG/FLAC) or procedural score track to the project")]
    async fn add_audio_track(
        &self,
        Parameters(p): Parameters<AddAudioTrackInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .add_audio_track(&p.project_id, p.track, p.replace_existing)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "add_dialogue", description = "Add or replace a spoken dialogue line in a shot (text, character, timing, optional Piper voice or recorded audio asset)")]
    async fn add_dialogue(
        &self,
        Parameters(p): Parameters<AddDialogueInput>,
    ) -> Result<Json<SceneIR>, ErrorData> {
        let ir = self
            .engine
            .add_dialogue(&p.project_id, &p.shot_id, p.line)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ir))
    }

    #[tool(name = "prepare_dialogue", description = "Generate dialogue audio with local Piper TTS, compute phoneme lip-sync with Rhubarb, write subtitles and update facial animation")]
    async fn prepare_dialogue(
        &self,
        Parameters(p): Parameters<PrepareDialogueInput>,
    ) -> Result<Json<crate::realism::DialogueReport>, ErrorData> {
        let r = self
            .engine
            .prepare_dialogue(&p.project_id, p.shot_id.as_deref(), p.force)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(r))
    }

    #[tool(name = "get_voice_tools_status", description = "Report whether Piper TTS, installed voices and Rhubarb Lip Sync are available on the server")]
    async fn get_voice_tools_status(&self) -> Result<Json<VoiceStatusResult>, ErrorData> {
        Ok(Json(VoiceStatusResult { tools: sceneforge_media::voice::voice_tools_status().await }))
    }

    #[tool(name = "enhance_production_realism", description = "Automatically dress every environment with a matching photoreal HDRI, PBR ground material and scanned scatter models, and optionally switch to path-traced Cycles quality")]
    async fn enhance_production_realism(
        &self,
        Parameters(p): Parameters<EnhanceRealismInput>,
    ) -> Result<Json<crate::realism::RealismReport>, ErrorData> {
        let r = self
            .engine
            .enhance_production_realism(
                &p.project_id,
                p.render_profile,
                p.scatter_density.unwrap_or(1.0),
                p.include_models.unwrap_or(true),
            )
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(r))
    }

    #[tool(name = "get_project_resources", description = "Retrieve full project record, artifacts, and asset manifest")]
    async fn get_project_resources(
        &self,
        Parameters(ProjectIdInput { project_id }): Parameters<ProjectIdInput>,
    ) -> Result<Json<ProjectResourcesResult>, ErrorData> {
        let (project, artifacts, asset_manifest) = self
            .engine
            .get_project_resources(&project_id)
            .await
            .map_err(to_mcp_err)?;
        Ok(Json(ProjectResourcesResult {
            project,
            artifacts,
            asset_manifest,
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for SceneForgeMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new("sceneforge-mcp", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            "SceneForge Rust-native AI animation production studio. Use create_production or specialist tools to plan, compile, render via Blender workers, inspect frames, and assemble final video. \
For photoreal results: (1) enhance_production_realism to dress environments with Poly Haven HDRIs, PBR ground and scanned scatter models; \
(2) import rigged characters (import_asset_from_url / import_uploaded_asset_files with a licence) and assign_character_model; motion-capture clips go in generate_animation's `motion` field; \
(3) add_dialogue then prepare_dialogue for Piper voices, Rhubarb lip-sync and subtitles; \
(4) render with the standard or cinematic profile (Cycles path tracing, simulated Mantaflow fire/smoke); \
(5) inspect_render returns measured exposure/flicker metrics and in-Blender framing/occlusion checks with suggested fixes.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let projects = self.engine.db.list_projects().await.map_err(to_mcp_err)?;
        let mut resources = vec![
            Resource::new("sceneforge://projects", "All SceneForge Projects")
                .with_mime_type("application/json"),
        ];
        for p in projects {
            resources.push(
                Resource::new(
                    format!("sceneforge://projects/{}/sceneir", p.id),
                    format!("SceneIR: {}", p.title),
                )
                .with_mime_type("application/json"),
            );
        }
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri.as_str();
        if uri == "sceneforge://projects" {
            let projects = self.engine.db.list_projects().await.map_err(to_mcp_err)?;
            let text = serde_json::to_string_pretty(&projects)
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::TextResourceContents {
                    uri: request.uri,
                    mime_type: Some("application/json".into()),
                    text,
                    meta: None,
                },
            ])
            .into());
        }

        if let Some(rest) = uri.strip_prefix("sceneforge://projects/") {
            if let Some(pid) = rest.strip_suffix("/sceneir") {
                let proj = self
                    .engine
                    .db
                    .get_project(pid)
                    .await
                    .map_err(to_mcp_err)?
                    .ok_or_else(|| ErrorData::invalid_params(format!("project {pid} not found"), None))?;
                let text = serde_json::to_string_pretty(&proj.scene_ir)
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                return Ok(ReadResourceResult::new(vec![
                    ResourceContents::TextResourceContents {
                        uri: request.uri,
                        mime_type: Some("application/json".into()),
                        text,
                        meta: None,
                    },
                ])
                .into());
            }
        }

        Err(ErrorData::invalid_params(
            format!("unknown resource URI: {uri}"),
            None,
        ))
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        let prompt = Prompt::new(
            "direct_animation_production",
            Some("Guide Claude Code or Google Antigravity through an end-to-end SceneForge production"),
            None,
        );
        Ok(ListPromptsResult::with_all_items(vec![prompt]))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        if request.name != "direct_animation_production" {
            return Err(ErrorData::invalid_params("unknown prompt", None));
        }
        let msg = PromptMessage::new_text(
            Role::User,
            "Direct a SceneForge animated production: 1) Call create_production with the user's creative prompt. 2) Refine storyboard/characters/camera/lighting/VFX if needed. 3) Compile and submit render jobs (continue_production or render_shot). 4) Monitor get_production_status and get_render_job_status. 5) Call inspect_render on completed frames and fix any affected shots via revise_production. 6) Call assemble_video / export_production for the final MP4 and editable .blend project.",
        );
        Ok(GetPromptResult::new(vec![msg])
            .with_description("End-to-end SceneForge AI director workflow")
            .into())
    }
}
