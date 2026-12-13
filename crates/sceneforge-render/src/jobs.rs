use sceneforge_core::SceneForgeError;

/// Validated job states matching PRD Section 17.5.
pub const VALID_JOB_STATES: &[&str] = &[
    "QUEUED",
    "ASSIGNED",
    "DOWNLOADING",
    "PREPARING",
    "RENDERING",
    "UPLOADING",
    "VALIDATING",
    "COMPLETED",
    "FAILED",
    "RETRY_PENDING",
    "REASSIGNED",
    "RETRYING",
    "CANCELLED",
    "WORKER_OFFLINE",
    "PAUSED",
    "NEEDS_ATTENTION",
];

pub fn validate_job_state(state: &str) -> Result<(), SceneForgeError> {
    if VALID_JOB_STATES.contains(&state) {
        Ok(())
    } else {
        Err(SceneForgeError::Validation(format!(
            "invalid job state: {state}"
        )))
    }
}
