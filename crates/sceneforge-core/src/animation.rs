use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Motion categories defined in PRD Section 10.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MotionCategory {
    Locomotion,
    Basic,
    Combat,
    Acting,
    Interaction,
    Dance,
    Facial,
    Secondary,
}

/// Three animation layers from PRD Section 10.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnimationLayer {
    Library,
    Procedural,
    ExternalMotion,
}

/// Reusable motion action preset in the motion library.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MotionActionSpec {
    pub id: String,
    pub name: String,
    pub category: MotionCategory,
    pub layer: AnimationLayer,
    pub default_duration_frames: u32,
    pub loopable: bool,
    pub description: String,
    pub rig_requirements: Vec<String>,
}

/// Persistent character motion state across shot cuts (PRD Section 10.4).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CharacterContinuityState {
    pub character_id: String,
    pub position: [f32; 3],
    pub rotation_euler: [f32; 3],
    pub speed: f32,
    pub active_action: String,
    pub expression: String,
    pub active_props: Vec<String>,
    pub timeline_frame: u32,
}
