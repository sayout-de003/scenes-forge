use async_trait::async_trait;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::errors::RenderError;
use crate::scene_ir::{RenderProfile, SceneIR};

/// Validated typed operation targeting the renderer adapter (never arbitrary AI Python).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RendererOperation {
    InitScene {
        project_id: String,
        title: String,
        fps: u32,
        resolution: [u32; 2],
        frame_start: u32,
        frame_end: u32,
        render_profile: RenderProfile,
        preferred_engine: String,
        samples: u32,
        seed: u64,
        dimension: String,
    },
    CreateEnvironment {
        shot_id: String,
        environment_id: String,
        category: String,
        preset: String,
        seed: u64,
        terrain_variation: f32,
        vegetation_density: f32,
        fog_density: f32,
        sky_color: [f32; 4],
        sun_elevation_deg: f32,
        ground_color: Option<[f32; 4]>,
        foliage_color: Option<[f32; 4]>,
        #[serde(default)]
        hdri: Option<crate::scene_ir::HdriIR>,
        #[serde(default)]
        ground_material: Option<crate::scene_ir::TextureSetIR>,
        #[serde(default)]
        scatter: Vec<crate::scene_ir::ScatterIR>,
        #[serde(default)]
        set_pieces: Vec<crate::scene_ir::PlacedModelIR>,
        #[serde(default)]
        scene_model: Option<crate::scene_ir::ModelRefIR>,
    },
    CreateCharacter {
        character_id: String,
        name: String,
        archetype: String,
        rig_type: String,
        height_meters: f32,
        scale: f32,
        build_factor: f32,
        skin_color: [f32; 4],
        primary_outfit_color: [f32; 4],
        accent_color: [f32; 4],
        hair_color: [f32; 4],
        outfit_style: String,
        accessories: Vec<String>,
        initial_position: [f32; 3],
        initial_rotation: [f32; 3],
        #[serde(default)]
        default_expression: String,
        #[serde(default)]
        model: Option<crate::scene_ir::CharacterModelIR>,
    },
    AttachProp {
        prop_id: String,
        name: String,
        kind: String,
        attach_to_character: Option<String>,
        position: [f32; 3],
        scale: f32,
        color: Option<[f32; 4]>,
        #[serde(default)]
        model: Option<crate::scene_ir::ModelRefIR>,
    },
    ApplyAnimation {
        shot_id: String,
        character_id: String,
        action: String,
        expression: Option<String>,
        frame_start: u32,
        frame_end: u32,
        start_position: Option<[f32; 3]>,
        end_position: Option<[f32; 3]>,
        facing_deg: Option<f32>,
        intensity: f32,
        loop_motion: bool,
        #[serde(default)]
        motion: Option<crate::scene_ir::MotionClipIR>,
    },
    /// Facial performance: expression changes, automatic blinks and
    /// frame-accurate visemes from timed mouth cues (lip-sync).
    ApplyFacial {
        shot_id: String,
        character_id: String,
        /// `(local_frame, expression)` keys.
        expressions: Vec<(u32, String)>,
        mouth_cues: Vec<FrameMouthCue>,
        blink_seed: u64,
        frame_start: u32,
        frame_end: u32,
    },
    SetupCamera {
        shot_id: String,
        camera_type: String,
        movement: String,
        position: Option<[f32; 3]>,
        target: Option<[f32; 3]>,
        focal_length_mm: f32,
        aperture_fstop: f32,
        focus_target: Option<String>,
        depth_of_field: bool,
        camera_shake: f32,
        frame_start: u32,
        frame_end: u32,
    },
    SetupLighting {
        shot_id: String,
        preset: String,
        key_energy: f32,
        key_color: Option<[f32; 3]>,
        volumetric_fog: bool,
        frame_start: u32,
        frame_end: u32,
    },
    CreateVfx {
        shot_id: String,
        effect_type: String,
        target_character: Option<String>,
        position: Option<[f32; 3]>,
        intensity: f32,
        color: Option<[f32; 4]>,
        frame_start: u32,
        frame_end: u32,
    },
    #[serde(rename = "create_2d_layer", alias = "create2d_layer")]
    Create2dLayer {
        shot_id: String,
        layer_id: String,
        style: String,
        z_depth: f32,
        strokes: Vec<crate::scene_ir::Stroke2dIR>,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        pivot: [f32; 2],
        #[serde(default)]
        keyframes: Vec<crate::scene_ir::Keyframe2dIR>,
        #[serde(default)]
        frames: Vec<crate::scene_ir::Frame2dIR>,
        frame_start: u32,
        frame_end: u32,
    },
}

/// A mouth shape held over local shot frames `[frame_start, frame_end)`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct FrameMouthCue {
    pub frame_start: u32,
    pub frame_end: u32,
    /// Rhubarb shape A-H or X (rest).
    pub shape: String,
}

/// Compiled shot bundle with deterministic dependency hash for incremental builds.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CompiledShot {
    pub shot_id: String,
    pub order_index: usize,
    pub frame_start: u32,
    pub frame_end: u32,
    pub dependency_hash: String,
    pub operations: Vec<RendererOperation>,
}

impl CompiledShot {
    /// Every registry asset id referenced by this shot's operations (models,
    /// HDRIs, textures, motion clips) so workers can fetch the bundles.
    pub fn referenced_asset_ids(&self) -> Vec<String> {
        fn walk(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
            match v {
                serde_json::Value::Object(m) => {
                    for (k, val) in m {
                        if k == "asset_id" {
                            if let Some(s) = val.as_str() {
                                out.insert(s.to_string());
                            }
                        }
                        walk(val, out);
                    }
                }
                serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
                _ => {}
            }
        }
        let mut out = std::collections::BTreeSet::new();
        if let Ok(v) = serde_json::to_value(&self.operations) {
            walk(&v, &mut out);
        }
        out.into_iter().collect()
    }
}

/// Output of compiling a `SceneIR` via `SceneCompiler` / `RendererAdapter`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CompiledScene {
    pub project_id: String,
    pub scene_ir_hash: String,
    pub compiler_version: String,
    pub compiled_at: DateTime<Utc>,
    pub total_frames: u32,
    pub fps: u32,
    pub resolution: [u32; 2],
    pub render_profile: RenderProfile,
    pub shots: Vec<CompiledShot>,
    pub invalidated_shots: Vec<String>,
    pub reused_shots: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ValidationIssue {
    pub code: String,
    pub severity: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ValidationReport {
    pub valid: bool,
    pub issues: Vec<ValidationIssue>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderJobRef {
    pub job_id: String,
    pub project_id: String,
    pub shot_id: String,
    pub status: String,
    pub frame_start: u32,
    pub frame_end: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportManifest {
    pub project_id: String,
    pub exported_at: DateTime<Utc>,
    pub blend_files: Vec<String>,
    pub scene_ir_path: String,
    pub video_paths: Vec<String>,
    pub frame_count: usize,
    pub asset_hashes: Vec<String>,
}

/// Renderer independence abstraction mandated by PRD Section 28.
#[async_trait]
pub trait RendererAdapter: Send + Sync {
    async fn compile_scene(&self, scene: &SceneIR) -> Result<CompiledScene, RenderError>;

    async fn validate_scene(&self, scene: &CompiledScene) -> Result<ValidationReport, RenderError>;

    async fn render_shot(
        &self,
        scene: &CompiledScene,
        shot_id: &str,
    ) -> Result<RenderJobRef, RenderError>;

    async fn export_project(
        &self,
        scene: &CompiledScene,
    ) -> Result<ExportManifest, RenderError>;
}
