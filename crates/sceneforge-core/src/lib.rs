//! Core domain types, SceneIR schema, errors, and renderer trait for SceneForge.

pub mod animation;
pub mod assets;
pub mod errors;
pub mod project;
pub mod renderer;
pub mod scene_ir;
pub mod timeline;

pub use errors::{RenderError, SceneForgeError};
pub use renderer::{
    CompiledScene, CompiledShot, ExportManifest, RenderJobRef, RendererAdapter, ValidationIssue,
    ValidationReport,
};
pub use scene_ir::SceneIR;
