use std::collections::HashSet;

use chrono::Utc;
use schemars::schema_for;
use sceneforge_core::{SceneIR, ValidationIssue, ValidationReport};

/// Generate the JSON Schema for `SceneIR` via `schemars` (PRD Section 4.1 & 8).
pub fn scene_ir_json_schema() -> serde_json::Value {
    let schema = schema_for!(SceneIR);
    serde_json::to_value(schema).unwrap_or_else(|_| serde_json::json!({}))
}

/// Validate a `SceneIR` structurally against its JSON Schema and semantically for production safety.
pub fn validate_scene_ir(scene: &SceneIR) -> ValidationReport {
    let mut issues = Vec::new();

    if scene.schema_version.trim().is_empty() {
        issues.push(ValidationIssue {
            code: "MISSING_SCHEMA_VERSION".into(),
            severity: "error".into(),
            path: "$.schema_version".into(),
            message: "schema_version must not be empty".into(),
        });
    }

    if scene.project_id.trim().is_empty() {
        issues.push(ValidationIssue {
            code: "MISSING_PROJECT_ID".into(),
            severity: "error".into(),
            path: "$.project_id".into(),
            message: "project_id must not be empty".into(),
        });
    }

    if scene.project.fps == 0 || scene.project.fps > 120 {
        issues.push(ValidationIssue {
            code: "INVALID_FPS".into(),
            severity: "error".into(),
            path: "$.project.fps".into(),
            message: format!("fps {} must be between 1 and 120", scene.project.fps),
        });
    }

    let [w, h] = scene.project.resolution;
    if !(128..=7680).contains(&w) || !(128..=4320).contains(&h) {
        issues.push(ValidationIssue {
            code: "INVALID_RESOLUTION".into(),
            severity: "error".into(),
            path: "$.project.resolution".into(),
            message: format!("resolution [{w}, {h}] outside valid bounds [128..7680, 128..4320]"),
        });
    }

    if scene.shots.is_empty() {
        issues.push(ValidationIssue {
            code: "NO_SHOTS".into(),
            severity: "error".into(),
            path: "$.shots".into(),
            message: "SceneIR must contain at least one shot".into(),
        });
    }

    // Validate JSON Schema roundtrip
    if let Ok(val) = serde_json::to_value(scene) {
        let schema_val = scene_ir_json_schema();
        if let Ok(validator) = jsonschema::validator_for(&schema_val) {
            for err in validator.iter_errors(&val) {
                issues.push(ValidationIssue {
                    code: "JSON_SCHEMA_VIOLATION".into(),
                    severity: "error".into(),
                    path: err.instance_path.to_string(),
                    message: err.to_string(),
                });
            }
        }
    }

    let declared_chars: HashSet<&str> = scene
        .characters
        .iter()
        .map(|c| c.id.as_str())
        .chain(scene.assets.characters.iter().map(String::as_str))
        .collect();
    let declared_envs: HashSet<&str> = scene
        .environments
        .iter()
        .map(|e| e.id.as_str())
        .chain(scene.assets.environments.iter().map(String::as_str))
        .collect();

    let mut seen_shot_ids = HashSet::new();
    for (idx, shot) in scene.shots.iter().enumerate() {
        if !seen_shot_ids.insert(shot.id.as_str()) {
            issues.push(ValidationIssue {
                code: "DUPLICATE_SHOT_ID".into(),
                severity: "error".into(),
                path: format!("$.shots[{idx}].id"),
                message: format!("duplicate shot id '{}'", shot.id),
            });
        }
        if shot.duration_frames == 0 {
            issues.push(ValidationIssue {
                code: "ZERO_DURATION_SHOT".into(),
                severity: "error".into(),
                path: format!("$.shots[{idx}].duration_frames"),
                message: format!("shot '{}' has 0 frames", shot.id),
            });
        }
        if !declared_envs.contains(shot.environment.as_str()) {
            issues.push(ValidationIssue {
                code: "UNKNOWN_ENVIRONMENT".into(),
                severity: "error".into(),
                path: format!("$.shots[{idx}].environment"),
                message: format!(
                    "shot '{}' references undeclared environment '{}'",
                    shot.id, shot.environment
                ),
            });
        }
        for cid in &shot.characters {
            if !declared_chars.contains(cid.as_str()) {
                issues.push(ValidationIssue {
                    code: "UNKNOWN_CHARACTER".into(),
                    severity: "error".into(),
                    path: format!("$.shots[{idx}].characters"),
                    message: format!(
                        "shot '{}' references undeclared character '{}'",
                        shot.id, cid
                    ),
                });
            }
        }
        for anim in &shot.animation {
            if !declared_chars.contains(anim.character_id.as_str()) {
                issues.push(ValidationIssue {
                    code: "UNKNOWN_ANIMATION_CHARACTER".into(),
                    severity: "error".into(),
                    path: format!("$.shots[{idx}].animation"),
                    message: format!(
                        "shot '{}' animation references undeclared character '{}'",
                        shot.id, anim.character_id
                    ),
                });
            }
        }
        if shot.camera.focal_length_mm <= 1.0 || shot.camera.focal_length_mm > 500.0 {
            issues.push(ValidationIssue {
                code: "INVALID_FOCAL_LENGTH".into(),
                severity: "error".into(),
                path: format!("$.shots[{idx}].camera.focal_length_mm"),
                message: format!(
                    "shot '{}' focal length {}mm out of range (1..500)",
                    shot.id, shot.camera.focal_length_mm
                ),
            });
        }
    }

    // Continuity QA across shots (PRD 10.4 & 19.3).
    issues.extend(crate::continuity::check_continuity(scene));

    let has_errors = issues.iter().any(|i| i.severity == "error");
    ValidationReport {
        valid: !has_errors,
        issues,
        checked_at: Utc::now(),
    }
}
