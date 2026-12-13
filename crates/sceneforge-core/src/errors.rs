use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Structured application error for SceneForge core, API, MCP, compiler, and media layers.
#[derive(Debug, Error)]
pub enum SceneForgeError {
    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Compilation error: {0}")]
    Compilation(String),

    #[error("Asset error: {0}")]
    Asset(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Worker error: {0}")]
    Worker(String),

    #[error("Media processing error: {0}")]
    Media(String),

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl SceneForgeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "NOT_FOUND",
            Self::Validation(_) => "VALIDATION_ERROR",
            Self::Compilation(_) => "COMPILATION_ERROR",
            Self::Asset(_) => "ASSET_ERROR",
            Self::Unauthorized(_) => "UNAUTHORIZED",
            Self::Conflict(_) => "CONFLICT",
            Self::Worker(_) => "WORKER_ERROR",
            Self::Media(_) => "MEDIA_ERROR",
            Self::Storage(_) => "STORAGE_ERROR",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }
}

/// Errors emitted by `RendererAdapter` implementations.
#[derive(Debug, Error, Serialize, Deserialize)]
pub enum RenderError {
    #[error("Scene compilation failed: {0}")]
    CompileFailed(String),

    #[error("Scene validation failed: {0}")]
    ValidationFailed(String),

    #[error("Render execution failed: {0}")]
    ExecutionFailed(String),

    #[error("Export failed: {0}")]
    ExportFailed(String),

    #[error("Unsupported capability: {0}")]
    Unsupported(String),

    #[error("IO error: {0}")]
    Io(String),
}
