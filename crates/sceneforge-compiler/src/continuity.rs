//! Continuity QA (PRD Section 10.4 & 19.3).
//!
//! Deterministic checks across consecutive shots: character identity,
//! position (teleportation), environment, lighting and camera direction.
//! Findings are reported as `ValidationIssue`s with `CONTINUITY_*` codes so
//! they flow through the same validation report as structural checks.

use std::collections::{HashMap, HashSet};

use sceneforge_core::{scene_ir::ShotSpecIR, SceneIR, ValidationIssue};

/// Maximum distance (scene units / metres) a character may "jump" across a cut
/// within the same scene before it is flagged as teleportation.
pub const TELEPORT_THRESHOLD: f32 = 1.5;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Map shot_id -> scene_id so cuts between different scenes are allowed to
/// change location/lighting freely.
fn shot_scene_index(scene: &SceneIR) -> HashMap<&str, &str> {
    let mut idx = HashMap::new();
    for sc in &scene.scenes {
        for sid in &sc.shot_ids {
            idx.insert(sid.as_str(), sc.id.as_str());
        }
    }
    idx
}

/// Where each character starts and ends inside a shot (from its animation clips).
fn character_positions(shot: &ShotSpecIR, ch_id: &str) -> (Option<[f32; 3]>, Option<[f32; 3]>) {
    let mut clips: Vec<_> = shot
        .animation
        .iter()
        .filter(|a| a.character_id == ch_id)
        .collect();
    clips.sort_by_key(|a| a.start_frame_offset);
    let start = clips.iter().find_map(|a| a.start_position);
    let end = clips
        .iter()
        .rev()
        .find_map(|a| a.end_position.or(a.start_position));
    (start, end)
}

/// Run all continuity checks and return issues (warnings unless noted).
pub fn check_continuity(scene: &SceneIR) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let scene_of = shot_scene_index(scene);
    let known_chars: HashSet<&str> = scene.characters.iter().map(|c| c.id.as_str()).collect();

    // Character identity: each character id must resolve to exactly one spec.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for c in &scene.characters {
        *seen.entry(c.id.as_str()).or_default() += 1;
    }
    for (id, n) in &seen {
        if *n > 1 {
            issues.push(ValidationIssue {
                code: "CONTINUITY_DUPLICATE_CHARACTER_IDENTITY".into(),
                severity: "error".into(),
                path: "$.characters".into(),
                message: format!(
                    "character '{id}' is defined {n} times; identity must be unique across all shots"
                ),
            });
        }
    }

    // Last known end-position per character, carried across cuts.
    let mut last_pos: HashMap<&str, ([f32; 3], &str)> = HashMap::new();
    for c in &scene.characters {
        last_pos.insert(c.id.as_str(), (c.initial_position, ""));
    }

    for (i, shot) in scene.shots.iter().enumerate() {
        let path = format!("$.shots[{i}]");

        // Animation references a character not cast in the shot.
        let cast: HashSet<&str> = shot.characters.iter().map(String::as_str).collect();
        for anim in &shot.animation {
            if !cast.contains(anim.character_id.as_str()) {
                issues.push(ValidationIssue {
                    code: "CONTINUITY_UNCAST_CHARACTER_ANIMATED".into(),
                    severity: "warning".into(),
                    path: format!("{path}.animation"),
                    message: format!(
                        "shot '{}' animates '{}' who is not listed in the shot's characters",
                        shot.id, anim.character_id
                    ),
                });
            }
        }

        // Position continuity (teleportation) within the same scene.
        for ch in &shot.characters {
            if !known_chars.contains(ch.as_str()) {
                continue; // structural validation reports unknown characters
            }
            let (start, end) = character_positions(shot, ch);
            if let (Some(start), Some((prev, prev_shot))) = (start, last_pos.get(ch.as_str())) {
                let same_scene = !prev_shot.is_empty()
                    && scene_of.get(prev_shot) == scene_of.get(shot.id.as_str())
                    && scene_of.contains_key(shot.id.as_str());
                let d = dist(*prev, start);
                if same_scene && d > TELEPORT_THRESHOLD {
                    issues.push(ValidationIssue {
                        code: "CONTINUITY_CHARACTER_TELEPORT".into(),
                        severity: "warning".into(),
                        path: format!("{path}.animation"),
                        message: format!(
                            "'{ch}' ends shot '{prev_shot}' at {prev:?} but starts shot '{}' at {start:?} ({d:.2} units apart, same scene)",
                            shot.id
                        ),
                    });
                }
            }
            if let Some(end) = end.or(start) {
                last_pos.insert(ch.as_str(), (end, shot.id.as_str()));
            } else if let Some(entry) = last_pos.get_mut(ch.as_str()) {
                entry.1 = shot.id.as_str();
            }
        }

        if i == 0 {
            continue;
        }
        let prev = &scene.shots[i - 1];
        let same_scene = match (
            scene_of.get(prev.id.as_str()),
            scene_of.get(shot.id.as_str()),
        ) {
            (Some(a), Some(b)) => a == b,
            // No explicit scene grouping: treat consecutive shots in the same
            // environment as one continuous scene.
            _ => prev.environment == shot.environment,
        };
        if !same_scene {
            continue;
        }

        if prev.environment != shot.environment {
            issues.push(ValidationIssue {
                code: "CONTINUITY_ENVIRONMENT_CHANGE".into(),
                severity: "warning".into(),
                path: format!("{path}.environment"),
                message: format!(
                    "shot '{}' changes environment '{}' -> '{}' inside the same scene",
                    shot.id, prev.environment, shot.environment
                ),
            });
        }

        let explicit_continuity = matches!(
            &shot.lighting,
            sceneforge_core::scene_ir::LightingSpecIR::Detailed(d) if d.maintain_continuity
        );
        if prev.lighting.preset_name() != shot.lighting.preset_name() && !explicit_continuity {
            issues.push(ValidationIssue {
                code: "CONTINUITY_LIGHTING_CHANGE".into(),
                severity: "warning".into(),
                path: format!("{path}.lighting"),
                message: format!(
                    "lighting changes '{}' -> '{}' between consecutive shots '{}' and '{}' of the same scene; confirm the screenplay requires it",
                    prev.lighting.preset_name(),
                    shot.lighting.preset_name(),
                    prev.id,
                    shot.id
                ),
            });
        }

        // 180-degree rule: camera crossing the subject line between cuts.
        if let (Some(pp), Some(pt), Some(cp), Some(ct)) = (
            prev.camera.position,
            prev.camera.target,
            shot.camera.position,
            shot.camera.target,
        ) {
            let side = |pos: [f32; 3], tgt: [f32; 3]| (pos[0] - tgt[0]).signum();
            let (a, b) = (side(pp, pt), side(cp, ct));
            if a != 0.0 && b != 0.0 && a != b {
                issues.push(ValidationIssue {
                    code: "CONTINUITY_CAMERA_AXIS_CROSSED".into(),
                    severity: "warning".into(),
                    path: format!("{path}.camera"),
                    message: format!(
                        "camera crosses the action line between shots '{}' and '{}' (180-degree rule)",
                        prev.id, shot.id
                    ),
                });
            }
        }

        // Characters vanishing mid-scene without an exit action.
        for ch in &prev.characters {
            if !shot.characters.contains(ch) {
                let exited = prev
                    .animation
                    .iter()
                    .any(|a| &a.character_id == ch && (a.action.contains("exit") || a.action.contains("walk") || a.action.contains("run")));
                if !exited {
                    issues.push(ValidationIssue {
                        code: "CONTINUITY_CHARACTER_DISAPPEARS".into(),
                        severity: "info".into(),
                        path: format!("{path}.characters"),
                        message: format!(
                            "'{ch}' is in shot '{}' but absent from following shot '{}' of the same scene without an exit action",
                            prev.id, shot.id
                        ),
                    });
                }
            }
        }
    }

    issues
}
