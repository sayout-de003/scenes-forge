use chrono::Utc;
use sceneforge_core::{
    timeline::resolve_timeline, CompiledScene, CompiledShot, SceneForgeError, SceneIR,
};
use sceneforge_storage::CompiledSceneCache;

use crate::{
    dependency::shot_dependency_hash, operations::compile_shot_operations,
    validation::validate_scene_ir,
};

pub const COMPILER_VERSION: &str = "2.0.0";

/// Deterministic, incremental SceneIR compiler (PRD Section 8.3).
#[derive(Debug, Clone)]
pub struct SceneCompiler {
    cache: CompiledSceneCache,
}

impl SceneCompiler {
    pub fn new(cache: CompiledSceneCache) -> Self {
        Self { cache }
    }

    pub async fn compile(&self, scene: &SceneIR) -> Result<CompiledScene, SceneForgeError> {
        let report = validate_scene_ir(scene);
        if !report.valid {
            let msgs: Vec<String> = report
                .issues
                .iter()
                .filter(|i| i.severity == "error")
                .map(|i| format!("{}: {}", i.path, i.message))
                .collect();
            return Err(SceneForgeError::Validation(msgs.join("; ")));
        }

        let scene_ir_hash = scene
            .canonical_hash()
            .map_err(|e| SceneForgeError::Compilation(e.to_string()))?;
        let spans = resolve_timeline(scene);
        let mut compiled_shots = Vec::with_capacity(scene.shots.len());
        let mut invalidated_shots = Vec::new();
        let mut reused_shots = Vec::new();

        for (shot, span) in scene.shots.iter().zip(spans.iter()) {
            let dep_hash = shot_dependency_hash(scene, shot);
            if let Some(mut cached) = self
                .cache
                .get_shot(&scene.project_id, &shot.id, &dep_hash)
                .await?
            {
                cached.order_index = span.order_index;
                cached.frame_start = span.start_frame;
                cached.frame_end = span.end_frame_inclusive;
                reused_shots.push(shot.id.clone());
                compiled_shots.push(cached);
                continue;
            }

            let operations = compile_shot_operations(scene, shot, span);
            let compiled = CompiledShot {
                shot_id: shot.id.clone(),
                order_index: span.order_index,
                frame_start: span.start_frame,
                frame_end: span.end_frame_inclusive,
                dependency_hash: dep_hash,
                operations,
            };
            self.cache.put_shot(&scene.project_id, &compiled).await?;
            invalidated_shots.push(shot.id.clone());
            compiled_shots.push(compiled);
        }

        let total_frames = spans.last().map(|s| s.end_frame_inclusive).unwrap_or(0);

        Ok(CompiledScene {
            project_id: scene.project_id.clone(),
            scene_ir_hash,
            compiler_version: COMPILER_VERSION.to_string(),
            compiled_at: Utc::now(),
            total_frames,
            fps: scene.project.fps,
            resolution: scene.project.resolution,
            render_profile: scene.project.render_profile,
            shots: compiled_shots,
            invalidated_shots,
            reused_shots,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sceneforge_core::scene_ir::*;
    use sceneforge_storage::StorageLayout;

    fn sample_scene(outfit_color: [f32; 4]) -> SceneIR {
        SceneIR {
            schema_version: "1.0".into(),
            project_id: "test_inc".into(),
            project: ProjectMetaIR {
                title: "Incremental Test".into(),
                fps: 24,
                resolution: [1280, 720],
                duration_frames: 48,
                render_profile: RenderProfile::Draft,
                style: "stylized_cinematic_3d".into(),
                dimension: ProductionDimension::Mode3d,
                art_direction: ArtDirectionIR::default(),
                seed: 7,
            },
            assets: AssetReferencesIR {
                characters: vec!["hero".into(), "creature".into()],
                environments: vec!["forest".into()],
                ..Default::default()
            },
            characters: vec![
                CharacterSpecIR { model: Default::default(),
                    id: "hero".into(),
                    name: "Hero".into(),
                    archetype: "warrior".into(),
                    version: 1,
                    asset_id: None,
                    proportions: CharacterProportionsIR::default(),
                    appearance: CharacterAppearanceIR {
                        primary_outfit_color: outfit_color,
                        ..Default::default()
                    },
                    rig_type: "biped_hero".into(),
                    default_expression: "determined".into(),
                    initial_position: [0.0, 0.0, 0.0],
                    initial_rotation: [0.0, 0.0, 0.0],
                },
                CharacterSpecIR { model: Default::default(),
                    id: "creature".into(),
                    name: "Guardian".into(),
                    archetype: "mythical_creature".into(),
                    version: 1,
                    asset_id: None,
                    proportions: CharacterProportionsIR {
                        height_meters: 4.5,
                        scale: 2.2,
                        build_factor: 1.5,
                    },
                    appearance: CharacterAppearanceIR::default(),
                    rig_type: "creature_quad_biped".into(),
                    default_expression: "neutral".into(),
                    initial_position: [0.0, 12.0, 0.0],
                    initial_rotation: [0.0, 0.0, 0.0],
                },
            ],
            environments: vec![EnvironmentSpecIR { scene_model: Default::default(), set_pieces: Default::default(), ground_material: Default::default(), hdri: Default::default(), scatter: Default::default(),
                id: "forest".into(),
                name: "Ancient Forest".into(),
                category: "natural".into(),
                preset: "ancient_forest".into(),
                seed: 99,
                terrain_variation: 0.4,
                vegetation_density: 0.8,
                atmosphere: AtmosphereIR::default(),
                ground_color: None,
                foliage_color: None,
            }],
            props: vec![],
            scenes: vec![],
            shots: vec![
                ShotSpecIR { dialogue: Default::default(),
                    id: "shot_001".into(),
                    purpose: "Hero intro".into(),
                    subject: "hero".into(),
                    duration_frames: 24,
                    environment: "forest".into(),
                    characters: vec!["hero".into()],
                    camera: CameraSpecIR {
                        camera_type: "medium".into(),
                        movement: "slow_dolly_in".into(),
                        position: None,
                        target: None,
                        focal_length_mm: 35.0,
                        aperture_fstop: 2.8,
                        focus_target: Some("hero".into()),
                        depth_of_field: true,
                        motion_blur: false,
                        camera_shake: 0.0,
                        composition: "rule_of_thirds".into(),
                    },
                    animation: vec![],
                    lighting: LightingSpecIR::Preset("golden_hour_forest".into()),
                    vfx: vec![],
                    layers_2d: vec![],
                    transition: None,
                },
                ShotSpecIR { dialogue: Default::default(),
                    id: "shot_002".into(),
                    purpose: "Creature reveal".into(),
                    subject: "creature".into(),
                    duration_frames: 24,
                    environment: "forest".into(),
                    characters: vec!["creature".into()],
                    camera: CameraSpecIR {
                        camera_type: "wide".into(),
                        movement: "crane_up".into(),
                        position: None,
                        target: None,
                        focal_length_mm: 28.0,
                        aperture_fstop: 4.0,
                        focus_target: Some("creature".into()),
                        depth_of_field: false,
                        motion_blur: false,
                        camera_shake: 0.0,
                        composition: "centered".into(),
                    },
                    animation: vec![],
                    lighting: LightingSpecIR::Preset("volumetric_forest".into()),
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
        }
    }

    #[tokio::test]
    async fn incremental_compilation_only_invalidates_affected_shots() {
        let tmp = std::env::temp_dir().join(format!("sf_comp_test_{}", uuid::Uuid::new_v4()));
        let layout = StorageLayout::new(&tmp);
        layout.ensure_base_dirs().await.unwrap();
        let compiler = SceneCompiler::new(CompiledSceneCache::new(layout));

        let scene1 = sample_scene([0.1, 0.2, 0.8, 1.0]);
        let res1 = compiler.compile(&scene1).await.unwrap();
        assert_eq!(res1.invalidated_shots, vec!["shot_001", "shot_002"]);
        assert!(res1.reused_shots.is_empty());

        // Change only hero's outfit color -> shot_001 invalidated, shot_002 reused!
        let scene2 = sample_scene([0.9, 0.1, 0.1, 1.0]);
        let res2 = compiler.compile(&scene2).await.unwrap();
        assert_eq!(res2.invalidated_shots, vec!["shot_001"]);
        assert_eq!(res2.reused_shots, vec!["shot_002"]);

        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
}
