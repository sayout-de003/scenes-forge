use sceneforge_core::{assets::AssetLicense, SceneForgeError};

/// Validate license provenance before storing or bundling an asset (PRD Section 25).
pub fn validate_license(license: &AssetLicense, require_commercial: bool) -> Result<(), SceneForgeError> {
    if license.spdx_id.trim().is_empty() {
        return Err(SceneForgeError::Validation(
            "asset license spdx_id must not be empty".into(),
        ));
    }
    if require_commercial && !license.commercial_use {
        return Err(SceneForgeError::Asset(format!(
            "asset license '{}' does not permit commercial use",
            license.spdx_id
        )));
    }
    Ok(())
}
