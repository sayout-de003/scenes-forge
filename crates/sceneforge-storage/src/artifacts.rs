use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Persisted artifact record for renders, .blend projects, SceneIR, audio, and MP4 exports.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactRecord {
    pub id: String,
    pub project_id: String,
    pub job_id: Option<String>,
    pub shot_id: Option<String>,
    pub kind: String,
    pub filename: String,
    pub content_type: String,
    pub sha256: String,
    pub storage_path: String,
    pub size_bytes: u64,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
}
