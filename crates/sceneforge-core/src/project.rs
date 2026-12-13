use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::scene_ir::SceneIR;

/// AI execution mode from PRD Section 5.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    Supervised,
    #[default]
    Autonomous,
    ReviewFirst,
}

/// Lifecycle stages of a production from PRD Section 6.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductionStage {
    #[default]
    CreativeInterpretation,
    ScreenplayAndDirection,
    VisualDevelopment,
    CharacterAndAssetProduction,
    EnvironmentProduction,
    StoryboardAndShotPlanning,
    Animation,
    Cinematography,
    VfxAndSound,
    SceneCompilation,
    PreviewAndInspection,
    Correction,
    FinalRendering,
    PostProduction,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRecord {
    pub id: String,
    pub title: String,
    pub creative_prompt: String,
    pub execution_mode: ExecutionMode,
    pub stage: ProductionStage,
    pub status: String,
    pub scene_ir: Option<SceneIR>,
    pub scene_ir_hash: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StoryboardShotSummary {
    pub shot_id: String,
    pub order_index: u32,
    pub purpose: String,
    pub subject: String,
    pub duration_frames: u32,
    pub environment: String,
    pub characters: Vec<String>,
    pub camera_type: String,
    pub camera_movement: String,
    pub lighting: String,
    pub approved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StoryboardRecord {
    pub project_id: String,
    pub screenplay_summary: String,
    pub shots: Vec<StoryboardShotSummary>,
}

/// Targeted QA finding (PRD Section 19.4).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct QaFinding {
    pub shot_id: String,
    pub issue: String,
    pub severity: String,
    pub details: String,
    pub suggested_operation: Option<serde_json::Value>,
    pub inspected_frames: Vec<String>,
}

/// Production status snapshot returned by REST and MCP tools.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProductionStatus {
    pub project_id: String,
    pub title: String,
    pub stage: ProductionStage,
    pub execution_mode: ExecutionMode,
    pub status: String,
    pub total_shots: usize,
    pub compiled_shots: usize,
    pub render_jobs_total: usize,
    pub render_jobs_completed: usize,
    pub active_workers: usize,
    pub artifacts_count: usize,
    pub pending_approvals: Vec<String>,
    pub latest_export_path: Option<String>,
    pub updated_at: DateTime<Utc>,
}
