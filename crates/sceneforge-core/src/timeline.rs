use serde::{Deserialize, Serialize};

use crate::scene_ir::SceneIR;

/// Resolved frame span for a single shot on the global timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShotTimelineSpan {
    pub shot_id: String,
    pub order_index: usize,
    pub start_frame: u32,
    pub end_frame_inclusive: u32,
    pub duration_frames: u32,
    pub start_sec: f64,
    pub duration_sec: f64,
}

/// Compute contiguous deterministic frame spans for every shot in a `SceneIR`.
pub fn resolve_timeline(scene: &SceneIR) -> Vec<ShotTimelineSpan> {
    let fps = scene.project.fps.max(1) as f64;
    let mut cursor = 1u32;
    let mut spans = Vec::with_capacity(scene.shots.len());

    for (idx, shot) in scene.shots.iter().enumerate() {
        let dur = shot.duration_frames.max(1);
        let end_frame = cursor + dur - 1;
        spans.push(ShotTimelineSpan {
            shot_id: shot.id.clone(),
            order_index: idx,
            start_frame: cursor,
            end_frame_inclusive: end_frame,
            duration_frames: dur,
            start_sec: (cursor - 1) as f64 / fps,
            duration_sec: dur as f64 / fps,
        });
        cursor = end_frame + 1;
    }

    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_ir::*;

    #[test]
    fn resolves_contiguous_shot_spans() {
        let scene = SceneIR {
            schema_version: "1.0".into(),
            project_id: "p1".into(),
            project: ProjectMetaIR {
                title: "Test".into(),
                fps: 24,
                resolution: [1280, 720],
                duration_frames: 72,
                render_profile: RenderProfile::Draft,
                style: "stylized".into(),
                dimension: ProductionDimension::Mode3d,
                art_direction: ArtDirectionIR::default(),
                seed: 1,
            },
            assets: AssetReferencesIR::default(),
            characters: vec![],
            environments: vec![],
            props: vec![],
            scenes: vec![],
            shots: vec![
                ShotSpecIR { dialogue: Default::default(),
                    id: "s1".into(),
                    purpose: "".into(),
                    subject: "".into(),
                    duration_frames: 24,
                    environment: "e1".into(),
                    characters: vec![],
                    camera: CameraSpecIR {
                        camera_type: "wide".into(),
                        movement: "static".into(),
                        position: None,
                        target: None,
                        focal_length_mm: 35.0,
                        aperture_fstop: 2.8,
                        focus_target: None,
                        depth_of_field: false,
                        motion_blur: false,
                        camera_shake: 0.0,
                        composition: "".into(),
                    },
                    animation: vec![],
                    lighting: LightingSpecIR::default(),
                    vfx: vec![],
                    layers_2d: vec![],
                    transition: None,
                },
                ShotSpecIR { dialogue: Default::default(),
                    id: "s2".into(),
                    purpose: "".into(),
                    subject: "".into(),
                    duration_frames: 48,
                    environment: "e1".into(),
                    characters: vec![],
                    camera: CameraSpecIR {
                        camera_type: "close_up".into(),
                        movement: "slow_dolly_in".into(),
                        position: None,
                        target: None,
                        focal_length_mm: 50.0,
                        aperture_fstop: 2.0,
                        focus_target: None,
                        depth_of_field: false,
                        motion_blur: false,
                        camera_shake: 0.0,
                        composition: "".into(),
                    },
                    animation: vec![],
                    lighting: LightingSpecIR::default(),
                    vfx: vec![],
                    layers_2d: vec![],
                    transition: None,
                },
            ],
            audio: vec![],
            subtitles: vec![],
            render_settings: RenderSettingsIR::default(),
            dependencies: vec![],
            provenance: ProvenanceIR::default(),
        };

        let spans = resolve_timeline(&scene);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].start_frame, 1);
        assert_eq!(spans[0].end_frame_inclusive, 24);
        assert_eq!(spans[1].start_frame, 25);
        assert_eq!(spans[1].end_frame_inclusive, 72);
    }
}
