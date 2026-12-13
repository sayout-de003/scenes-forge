use std::sync::Arc;

use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use sceneforge_assets::{
    library::{builtin_character_presets, builtin_environment_presets, builtin_prop_presets},
    procedural::{character_identity_hash, GenerateCharacterRequest},
    AssetRegistry,
};
use sceneforge_compiler::{validate_scene_ir, SceneCompiler};
use sceneforge_core::{
    assets::{AssetManifest, AssetRecord},
    project::{
        ExecutionMode, ProductionStage, ProductionStatus, ProjectRecord, QaFinding,
        StoryboardRecord, StoryboardShotSummary,
    },
    scene_ir::{
        ArtDirectionIR, AssetReferencesIR, AudioTrackIR, CameraSpecIR,
        CharacterSpecIR, EnvironmentSpecIR, LightingSpecIR, ProductionDimension, ProjectMetaIR,
        RenderProfile, RenderSettingsIR, SceneIR, ShotAnimationIR, ShotSpecIR,
        VfxSpecIR, VideoFormat,
    },
    CompiledScene, SceneForgeError, ValidationReport,
};
use sceneforge_media::{assemble_project_video, ffmpeg::FfmpegRunner, ExportResult};
use sceneforge_render::{
    workers::{register_worker, WorkerRegistrationRequest, WorkerRegistrationResponse},
    BlenderAdapter, RenderScheduler, SchedulerEvent,
};
use sceneforge_storage::{
    artifacts::ArtifactRecord,
    database::{RenderFrameRecord, RenderJobRecord, WorkerRecord},
    CompiledSceneCache, Database, StorageLayout,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProductionParams {
    pub title: Option<String>,
    pub creative_prompt: String,
    pub execution_mode: Option<ExecutionMode>,
    pub duration_seconds: Option<u32>,
    pub render_profile: Option<RenderProfile>,
    pub dimension: Option<ProductionDimension>,
    /// landscape (16:9 YouTube, default) or portrait (9:16 Shorts).
    #[serde(default)]
    pub video_format: Option<VideoFormat>,
    pub scene_ir: Option<SceneIR>,
    pub auto_submit_render: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProductionOutcome {
    pub project: ProjectRecord,
    pub compiled_scene: Option<CompiledScene>,
    pub render_jobs: Vec<RenderJobRecord>,
    pub stage_notes: String,
}

/// Shared production engine powering both REST (`sceneforge-api`) and MCP (`sceneforge-mcp`).
#[derive(Clone)]
pub struct ProductionEngine {
    pub db: Database,
    pub storage: StorageLayout,
    pub compiler: Arc<SceneCompiler>,
    pub assets: Arc<AssetRegistry>,
    pub scheduler: Arc<RenderScheduler>,
    pub blender: Arc<BlenderAdapter>,
    pub ffmpeg: Arc<FfmpegRunner>,
    pub events_tx: broadcast::Sender<SchedulerEvent>,
}

impl ProductionEngine {
    pub async fn initialize(database_url: &str, storage_root: &str) -> Result<Self, SceneForgeError> {
        let storage = StorageLayout::new(storage_root);
        storage.ensure_base_dirs().await?;

        let db = Database::connect(database_url).await?;
        let cache = CompiledSceneCache::new(storage.clone());
        let compiler = Arc::new(SceneCompiler::new(cache));
        let assets = Arc::new(AssetRegistry::new(db.clone(), storage.clone()));
        assets.seed_builtin_library().await?;

        let (events_tx, _) = broadcast::channel(512);
        let (scheduler, mut dispatch_rx) =
            RenderScheduler::new(db.clone(), storage.clone(), events_tx.clone());
        // Keep dispatch channel drained cleanly (workers poll claim endpoint; events notify SSE)
        tokio::spawn(async move {
            while let Some(_job_id) = dispatch_rx.recv().await {}
        });

        let blender = Arc::new(BlenderAdapter::new(compiler.clone(), db.clone()));
        let ffmpeg = Arc::new(FfmpegRunner::default());

        Ok(Self {
            db,
            storage,
            compiler,
            assets,
            scheduler: Arc::new(scheduler),
            blender,
            ffmpeg,
            events_tx,
        })
    }

    /// Build a deterministic starter SceneIR from a natural-language creative instruction
    /// without invoking any external LLM (the AI controller can refine any piece via specialist tools).
    pub fn scaffold_scene_ir_from_prompt(
        &self,
        project_id: &str,
        title: &str,
        prompt: &str,
        duration_seconds: u32,
        render_profile: RenderProfile,
        dimension: ProductionDimension,
        video_format: VideoFormat,
    ) -> SceneIR {
        let lower = prompt.to_lowercase();
        let fps = 24u32;
        let total_frames = (duration_seconds.max(4) * fps).max(24);

        let presets_chars = builtin_character_presets();
        let presets_envs = builtin_environment_presets();
        let presets_props = builtin_prop_presets();

        // Select environment deterministically
        let mut env = if lower.contains("vrindavan") || lower.contains("krishna") {
            presets_envs[1].clone()
        } else if lower.contains("temple") {
            presets_envs[2].clone()
        } else {
            presets_envs[0].clone()
        };
        env.id = "env_main".into();

        // Select primary character(s)
        let mut characters = Vec::new();
        let mut props = Vec::new();

        let is_krishna = lower.contains("krishna");
        let mut hero = if is_krishna {
            presets_chars[1].clone()
        } else {
            presets_chars[0].clone()
        };
        hero.id = if is_krishna {
            "krishna_001".into()
        } else {
            "warrior_001".into()
        };
        hero.initial_position = [0.0, 0.0, 0.0];
        characters.push(hero.clone());

        if is_krishna || lower.contains("flute") {
            let mut flute = presets_props[0].clone();
            flute.attach_to_character = Some(hero.id.clone());
            props.push(flute);
        } else if lower.contains("warrior") {
            let mut sword = presets_props[1].clone();
            sword.attach_to_character = Some(hero.id.clone());
            props.push(sword);
        }

        let has_creature =
            lower.contains("creature") || lower.contains("giant") || lower.contains("mythical");
        if has_creature {
            let mut creature = presets_chars[2].clone();
            creature.id = "guardian_001".into();
            creature.initial_position = [0.6, 11.5, 0.0];
            characters.push(creature);
        }

        // Build 4 cinematic shots summing to total_frames
        let s1 = (total_frames / 4).max(12);
        let s2 = (total_frames / 4).max(12);
        let s3 = (total_frames / 4).max(12);
        let s4 = total_frames.saturating_sub(s1 + s2 + s3).max(12);

        let lighting_preset = if is_krishna || lower.contains("golden") {
            "golden_hour_forest"
        } else {
            "volumetric_forest"
        };

        let mut shots = vec![
            ShotSpecIR { dialogue: Default::default(),
                id: "shot_001".into(),
                purpose: "Establish the character standing in the mystical forest".into(),
                subject: hero.id.clone(),
                duration_frames: s1,
                environment: env.id.clone(),
                characters: vec![hero.id.clone()],
                camera: CameraSpecIR {
                    camera_type: "establishing_wide".into(),
                    movement: "slow_dolly_in".into(),
                    position: Some([0.4, -7.2, 2.1]),
                    target: Some([0.0, 0.0, 1.25]),
                    focal_length_mm: 32.0,
                    aperture_fstop: 2.8,
                    focus_target: Some(hero.id.clone()),
                    depth_of_field: true,
                    motion_blur: false,
                    camera_shake: 0.0,
                    composition: "rule_of_thirds".into(),
                },
                animation: vec![ShotAnimationIR { motion: Default::default(),
                    character_id: hero.id.clone(),
                    action: if is_krishna {
                        "play_flute".into()
                    } else {
                        "stand_idle".into()
                    },
                    expression: Some("serene".into()),
                    start_frame_offset: 0,
                    duration_frames: Some(s1),
                    start_position: Some([0.0, 0.0, 0.0]),
                    end_position: Some([0.0, 0.0, 0.0]),
                    facing_deg: Some(0.0),
                    intensity: Some(1.0),
                    loop_motion: true,
                }],
                lighting: LightingSpecIR::Preset(lighting_preset.into()),
                vfx: vec![VfxSpecIR {
                    effect_type: "dust".into(),
                    target_character: None,
                    position: Some([0.0, 0.0, 1.5]),
                    intensity: 0.6,
                    color: Some([0.95, 0.85, 0.55, 1.0]),
                    start_frame_offset: 0,
                    duration_frames: Some(s1),
                }],
                layers_2d: vec![],
                transition: None,
            },
            ShotSpecIR { dialogue: Default::default(),
                id: "shot_002".into(),
                purpose: "Hero looks toward the sky as glowing magic particles gather".into(),
                subject: hero.id.clone(),
                duration_frames: s2,
                environment: env.id.clone(),
                characters: vec![hero.id.clone()],
                camera: CameraSpecIR {
                    camera_type: "medium".into(),
                    movement: "slow_dolly_in".into(),
                    position: Some([-1.1, -4.2, 1.5]),
                    target: Some([0.0, 0.0, 1.45]),
                    focal_length_mm: 45.0,
                    aperture_fstop: 2.2,
                    focus_target: Some(hero.id.clone()),
                    depth_of_field: true,
                    motion_blur: false,
                    camera_shake: 0.0,
                    composition: "hero_center_low_angle".into(),
                },
                animation: vec![ShotAnimationIR { motion: Default::default(),
                    character_id: hero.id.clone(),
                    action: if is_krishna {
                        "play_flute".into()
                    } else {
                        "look_up_sky".into()
                    },
                    expression: Some("wonder".into()),
                    start_frame_offset: 0,
                    duration_frames: Some(s2),
                    start_position: Some([0.0, 0.0, 0.0]),
                    end_position: Some([0.0, 0.0, 0.0]),
                    facing_deg: Some(0.0),
                    intensity: Some(1.0),
                    loop_motion: false,
                }],
                lighting: LightingSpecIR::Preset(lighting_preset.into()),
                vfx: vec![VfxSpecIR {
                    effect_type: "magic_particles".into(),
                    target_character: Some(hero.id.clone()),
                    position: Some([0.0, 0.0, 1.6]),
                    intensity: 1.2,
                    color: Some([0.35, 0.85, 1.0, 1.0]),
                    start_frame_offset: 0,
                    duration_frames: Some(s2),
                }],
                layers_2d: vec![],
                transition: None,
            },
            ShotSpecIR { dialogue: Default::default(),
                id: "shot_003".into(),
                purpose: "Close-up of expression change and swirling glowing energy".into(),
                subject: hero.id.clone(),
                duration_frames: s3,
                environment: env.id.clone(),
                characters: vec![hero.id.clone()],
                camera: CameraSpecIR {
                    camera_type: "close_up".into(),
                    movement: "orbit".into(),
                    position: Some([0.85, -2.5, 1.6]),
                    target: Some([0.0, 0.0, 1.5]),
                    focal_length_mm: 55.0,
                    aperture_fstop: 2.0,
                    focus_target: Some(hero.id.clone()),
                    depth_of_field: true,
                    motion_blur: false,
                    camera_shake: 0.0,
                    composition: "tight_portrait".into(),
                },
                animation: vec![ShotAnimationIR { motion: Default::default(),
                    character_id: hero.id.clone(),
                    action: if is_krishna {
                        "look_up_sky".into()
                    } else {
                        "raise_arms_wonder".into()
                    },
                    expression: Some("awe".into()),
                    start_frame_offset: 0,
                    duration_frames: Some(s3),
                    start_position: Some([0.0, 0.0, 0.0]),
                    end_position: Some([0.0, 0.0, 0.0]),
                    facing_deg: Some(15.0),
                    intensity: Some(1.0),
                    loop_motion: false,
                }],
                lighting: LightingSpecIR::Preset("dramatic_backlighting".into()),
                vfx: vec![VfxSpecIR {
                    effect_type: "magic_particles".into(),
                    target_character: Some(hero.id.clone()),
                    position: Some([0.0, 0.0, 1.5]),
                    intensity: 1.5,
                    color: Some([0.45, 0.92, 1.0, 1.0]),
                    start_frame_offset: 0,
                    duration_frames: Some(s3),
                }],
                layers_2d: vec![],
                transition: None,
            },
        ];

        // Shot 4: Creature emergence (or wide cinematic finale)
        let mut s4_chars = vec![hero.id.clone()];
        let mut s4_anims = vec![ShotAnimationIR { motion: Default::default(),
            character_id: hero.id.clone(),
            action: if has_creature {
                "turn_alert".into()
            } else {
                "play_flute".into()
            },
            expression: Some("determined".into()),
            start_frame_offset: 0,
            duration_frames: Some(s4),
            start_position: Some([0.0, 0.0, 0.0]),
            end_position: Some([0.0, 0.0, 0.0]),
            facing_deg: Some(if has_creature { 170.0 } else { 0.0 }),
            intensity: Some(1.0),
            loop_motion: false,
        }];

        if has_creature {
            s4_chars.push("guardian_001".into());
            s4_anims.push(ShotAnimationIR { motion: Default::default(),
                character_id: "guardian_001".into(),
                action: "emerge_colossus".into(),
                expression: Some("awakened".into()),
                start_frame_offset: 0,
                duration_frames: Some(s4),
                start_position: Some([0.5, 13.0, -0.6]),
                end_position: Some([0.5, 8.2, 0.0]),
                facing_deg: Some(180.0),
                intensity: Some(1.0),
                loop_motion: false,
            });
        }

        shots.push(ShotSpecIR { dialogue: Default::default(),
            id: "shot_004".into(),
            purpose: if has_creature {
                "Giant mythical creature emerges in the background behind the hero".into()
            } else {
                "Wide atmospheric finale across the enchanted forest".into()
            },
            subject: if has_creature {
                "guardian_001".into()
            } else {
                hero.id.clone()
            },
            duration_frames: s4,
            environment: env.id.clone(),
            characters: s4_chars,
            camera: CameraSpecIR {
                camera_type: "over_the_shoulder".into(),
                movement: "crane_up".into(),
                position: Some([-1.8, -5.2, 1.7]),
                target: Some([0.3, 6.0, 2.2]),
                focal_length_mm: 28.0,
                aperture_fstop: 3.2,
                focus_target: Some(if has_creature {
                    "guardian_001".into()
                } else {
                    hero.id.clone()
                }),
                depth_of_field: true,
                motion_blur: false,
                camera_shake: 0.0,
                composition: "depth_reveal".into(),
            },
            animation: s4_anims,
            lighting: LightingSpecIR::Preset("volumetric_forest".into()),
            vfx: vec![
                VfxSpecIR {
                    effect_type: "magic_particles".into(),
                    target_character: Some(hero.id.clone()),
                    position: Some([0.0, 0.0, 1.5]),
                    intensity: 1.4,
                    color: Some([0.35, 0.88, 1.0, 1.0]),
                    start_frame_offset: 0,
                    duration_frames: Some(s4),
                },
                VfxSpecIR {
                    effect_type: "fog".into(),
                    target_character: None,
                    position: Some([0.0, 7.0, 1.2]),
                    intensity: 1.1,
                    color: Some([0.28, 0.55, 0.72, 1.0]),
                    start_frame_offset: 0,
                    duration_frames: Some(s4),
                },
            ],
            layers_2d: vec![],
            transition: None,
        });

        if dimension != ProductionDimension::Mode3d {
            for shot in &mut shots {
                shot.layers_2d = build_shot_2d_layers(
                    shot,
                    &characters,
                    &env,
                    dimension == ProductionDimension::Mode2d,
                    fps,
                    video_format.is_portrait(),
                );
            }
        }

        let char_ids: Vec<String> = characters.iter().map(|c| c.id.clone()).collect();
        let prop_ids: Vec<String> = props.iter().map(|p| p.id.clone()).collect();

        SceneIR {
            schema_version: "1.0".into(),
            project_id: project_id.to_string(),
            project: ProjectMetaIR {
                title: title.to_string(),
                fps,
                resolution: video_format.resolution(),
                duration_frames: shots.iter().map(|s| s.duration_frames).sum(),
                render_profile,
                style: match dimension {
                    ProductionDimension::Mode2d => "flat_cutout_2d".into(),
                    ProductionDimension::Hybrid => "hybrid_2d_3d".into(),
                    ProductionDimension::Mode3d => "stylized_cinematic_3d".into(),
                },
                dimension,
                art_direction: ArtDirectionIR {
                    palette: vec!["#1f3c5d".into(), "#d8a638".into(), "#2b6f4b".into()],
                    lighting_language: lighting_preset.into(),
                    mood: "mystical_cinematic".into(),
                    reference_notes: prompt.to_string(),
                },
                seed: 2026,
            },
            assets: AssetReferencesIR {
                characters: char_ids,
                environments: vec![env.id.clone()],
                props: prop_ids,
                ..Default::default()
            },
            characters,
            environments: vec![env],
            props,
            scenes: vec![],
            shots,
            audio: vec![AudioTrackIR {
                id: "score_001".into(),
                kind: "music".into(),
                source_path: None,
                audio_asset_id: None,
                start_time_sec: 0.0,
                volume: 0.85,
                procedural_mood: Some(if is_krishna {
                    "devotional_flute".into()
                } else {
                    "epic_mystic".into()
                }),
            }],
            subtitles: vec![],
            render_settings: RenderSettingsIR::default(),
            dependencies: vec![],
            provenance: sceneforge_core::scene_ir::ProvenanceIR {
                controller: "external_ai_mcp".into(),
                creative_prompt: prompt.to_string(),
                license_summary: "CC0-1.0 procedural assets".into(),
            },
        }
    }

    pub async fn create_production(
        &self,
        params: CreateProductionParams,
    ) -> Result<ProductionOutcome, SceneForgeError> {
        let project_id = format!("proj_{}", uuid::Uuid::new_v4().simple());
        let title = params
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| {
                let first = params.creative_prompt.split('.').next().unwrap_or("SceneForge Production");
                first.chars().take(64).collect()
            });

        let exec_mode = params.execution_mode.unwrap_or(ExecutionMode::Autonomous);
        let duration_secs = params.duration_seconds.unwrap_or(15);
        let profile = params.render_profile.unwrap_or(RenderProfile::Preview);
        let dimension = params.dimension.unwrap_or(ProductionDimension::Mode3d);
        let video_format = params.video_format.unwrap_or_default();

        let mut scene_ir = match params.scene_ir {
            Some(mut ir) => {
                if params.video_format.is_some() {
                    ir.project.resolution = video_format.resolution();
                }
                ir
            }
            None => self.scaffold_scene_ir_from_prompt(
                &project_id,
                &title,
                &params.creative_prompt,
                duration_secs,
                profile,
                dimension,
                video_format,
            ),
        };
        scene_ir.project_id = project_id.clone();

        self.storage.ensure_project_dirs(&project_id).await?;
        let proj = self
            .db
            .create_project(&project_id, &title, &params.creative_prompt, exec_mode, Some(&scene_ir))
            .await?;

        for ch in &scene_ir.characters {
            let hash = character_identity_hash(ch);
            self.db
                .upsert_character(Some(&project_id), ch, &hash, ch.asset_id.as_deref())
                .await?;
        }

        let compiled = self.compile_snapshot(&scene_ir).await?;
        self.db
            .update_project_stage(&project_id, ProductionStage::SceneCompilation, "compiled")
            .await?;

        let mut jobs = Vec::new();
        if params.auto_submit_render.unwrap_or(false) && exec_mode == ExecutionMode::Autonomous {
            for shot in &compiled.shots {
                jobs.push(self.scheduler.submit_shot_job(&compiled, &shot.shot_id).await?);
            }
            self.db
                .update_project_stage(&project_id, ProductionStage::FinalRendering, "rendering")
                .await?;
        } else if exec_mode != ExecutionMode::Autonomous {
            self.db
                .update_project_stage(
                    &project_id,
                    ProductionStage::StoryboardAndShotPlanning,
                    "awaiting_approval",
                )
                .await?;
        }

        let updated = self
            .db
            .get_project(&project_id)
            .await?
            .unwrap_or(proj);

        self.db
            .record_event(
                Some(&project_id),
                None,
                "production.created",
                &serde_json::json!({ "shots": compiled.shots.len(), "jobs_queued": jobs.len() }),
            )
            .await?;

        Ok(ProductionOutcome {
            project: updated,
            compiled_scene: Some(compiled),
            render_jobs: jobs,
            stage_notes: "Project scaffolded, validated, and compiled deterministically.".into(),
        })
    }

    pub async fn continue_production(
        &self,
        project_id: &str,
    ) -> Result<ProductionOutcome, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let scene_ir = proj
            .scene_ir
            .as_ref()
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR yet".into()))?;

        let compiled = self.compile_snapshot(scene_ir).await?;

        // Execution-mode gate (PRD 5.5): supervised & review-first productions
        // need an explicit final_rendering approval before full dispatch.
        let pending = self.pending_approvals(project_id, proj.execution_mode).await?;
        if pending.iter().any(|s| s == "final_rendering") {
            self.db
                .update_project_stage(project_id, ProductionStage::PreviewAndInspection, "awaiting_approval")
                .await?;
            let updated = self.db.get_project(project_id).await?.unwrap_or(proj);
            return Ok(ProductionOutcome {
                project: updated,
                compiled_scene: Some(compiled),
                render_jobs: vec![],
                stage_notes: format!(
                    "Compiled. Final rendering is blocked until these stages are approved: {}. Use render_shot for previews, then approve_production_stage.",
                    pending.join(", ")
                ),
            });
        }

        let mut jobs = Vec::new();
        for shot in &compiled.shots {
            jobs.push(self.scheduler.submit_shot_job(&compiled, &shot.shot_id).await?);
        }
        self.db
            .update_project_stage(project_id, ProductionStage::FinalRendering, "rendering")
            .await?;
        let updated = self.db.get_project(project_id).await?.unwrap_or(proj);
        Ok(ProductionOutcome {
            project: updated,
            compiled_scene: Some(compiled),
            render_jobs: jobs,
            stage_notes: "Compiled scene and dispatched pending shots to render queue.".into(),
        })
    }

    pub async fn revise_production(
        &self,
        project_id: &str,
        updated_scene_ir: SceneIR,
        auto_dispatch_invalidated: bool,
    ) -> Result<ProductionOutcome, SceneForgeError> {
        let mut ir = updated_scene_ir;
        ir.project_id = project_id.to_string();
        let proj = self
            .db
            .update_project_scene_ir(
                project_id,
                &ir,
                Some(ProductionStage::Correction),
                Some("revised"),
            )
            .await?;

        let compiled = self.compile_snapshot(&ir).await?;
        let mut jobs = Vec::new();
        if auto_dispatch_invalidated {
            for sid in &compiled.invalidated_shots {
                jobs.push(self.scheduler.submit_shot_job(&compiled, sid).await?);
            }
        }
        Ok(ProductionOutcome {
            project: proj,
            compiled_scene: Some(compiled),
            render_jobs: jobs,
            stage_notes: "Revised SceneIR and incrementally recompiled affected shots only.".into(),
        })
    }

    pub async fn get_production_status(
        &self,
        project_id: &str,
    ) -> Result<ProductionStatus, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let jobs = self.db.list_render_jobs(Some(project_id)).await?;
        let workers = self.db.list_workers().await?;
        let artifacts = self.db.list_artifacts(project_id, None).await?;

        let total_shots = proj.scene_ir.as_ref().map(|s| s.shots.len()).unwrap_or(0);
        let render_jobs_completed = jobs.iter().filter(|j| j.status == "COMPLETED").count();
        let active_workers = workers.iter().filter(|w| w.status == "online").count();
        let latest_export_path = artifacts
            .iter()
            .find(|a| a.kind == "final_video")
            .map(|a| a.storage_path.clone());

        Ok(ProductionStatus {
            project_id: proj.id,
            title: proj.title,
            stage: proj.stage,
            execution_mode: proj.execution_mode,
            status: proj.status,
            total_shots,
            compiled_shots: total_shots,
            render_jobs_total: jobs.len(),
            render_jobs_completed,
            active_workers,
            artifacts_count: artifacts.len(),
            pending_approvals: self
                .pending_approvals(project_id, proj.execution_mode)
                .await
                .unwrap_or_default(),
            latest_export_path,
            updated_at: proj.updated_at,
        })
    }

    pub async fn approve_stage(
        &self,
        project_id: &str,
        stage: ProductionStage,
        approved: bool,
        reviewer: &str,
        notes: &str,
    ) -> Result<ProjectRecord, SceneForgeError> {
        let stage_str = serde_json::to_string(&stage)
            .unwrap_or_else(|_| "\"unknown\"".into())
            .trim_matches('"')
            .to_string();
        self.db
            .record_approval(project_id, &stage_str, approved, reviewer, notes)
            .await?;
        let status = if approved { "approved" } else { "revision_requested" };
        self.db.update_project_stage(project_id, stage, status).await?;
        self.db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))
    }

    pub async fn cancel_production(&self, project_id: &str) -> Result<ProjectRecord, SceneForgeError> {
        let jobs = self.db.list_render_jobs(Some(project_id)).await?;
        for job in jobs {
            if job.status != "COMPLETED" && job.status != "CANCELLED" {
                let _ = self.scheduler.cancel_job(&job.id).await;
            }
        }
        self.db
            .update_project_stage(project_id, ProductionStage::Cancelled, "cancelled")
            .await?;
        self.db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))
    }

    pub async fn create_storyboard(
        &self,
        project_id: &str,
        screenplay_summary: &str,
        shots: Vec<ShotSpecIR>,
    ) -> Result<StoryboardRecord, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj.scene_ir.unwrap_or_else(|| {
            self.scaffold_scene_ir_from_prompt(
                project_id,
                &proj.title,
                &proj.creative_prompt,
                15,
                RenderProfile::Preview,
                ProductionDimension::Mode3d,
                VideoFormat::Landscape,
            )
        });
        ir.shots = shots;
        ir.project.duration_frames = ir.shots.iter().map(|s| s.duration_frames).sum();
        self.db
            .update_project_scene_ir(
                project_id,
                &ir,
                Some(ProductionStage::StoryboardAndShotPlanning),
                Some("storyboard_ready"),
            )
            .await?;

        let summaries = ir
            .shots
            .iter()
            .enumerate()
            .map(|(i, s)| StoryboardShotSummary {
                shot_id: s.id.clone(),
                order_index: i as u32,
                purpose: s.purpose.clone(),
                subject: s.subject.clone(),
                duration_frames: s.duration_frames,
                environment: s.environment.clone(),
                characters: s.characters.clone(),
                camera_type: s.camera.camera_type.clone(),
                camera_movement: s.camera.movement.clone(),
                lighting: s.lighting.preset_name().to_string(),
                approved: false,
            })
            .collect();

        Ok(StoryboardRecord {
            project_id: project_id.to_string(),
            screenplay_summary: screenplay_summary.to_string(),
            shots: summaries,
        })
    }

    pub async fn create_or_generate_character(
        &self,
        project_id: Option<&str>,
        req: GenerateCharacterRequest,
    ) -> Result<(CharacterSpecIR, AssetRecord), SceneForgeError> {
        let (spec, asset) = self
            .assets
            .register_procedural_character(project_id, req)
            .await?;
        if let Some(pid) = project_id {
            if let Some(mut proj) = self.db.get_project(pid).await? {
                if let Some(ref mut ir) = proj.scene_ir {
                    ir.characters.retain(|c| c.id != spec.id);
                    ir.characters.push(spec.clone());
                    if !ir.assets.characters.contains(&spec.id) {
                        ir.assets.characters.push(spec.id.clone());
                    }
                    self.db.update_project_scene_ir(pid, ir, None, None).await?;
                }
            }
        }
        Ok((spec, asset))
    }

    pub async fn modify_character(
        &self,
        project_id: Option<&str>,
        character_id: &str,
        patch: serde_json::Value,
    ) -> Result<CharacterSpecIR, SceneForgeError> {
        let mut spec = self
            .db
            .get_character(character_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("character {character_id}")))?;

        if let Some(name) = patch.get("name").and_then(|v| v.as_str()) {
            spec.name = name.to_string();
        }
        if let Some(expr) = patch.get("default_expression").and_then(|v| v.as_str()) {
            spec.default_expression = expr.to_string();
        }
        if let Some(style) = patch.get("outfit_style").and_then(|v| v.as_str()) {
            spec.appearance.outfit_style = style.to_string();
        }
        if let Some(col) = patch.get("primary_outfit_color") {
            if let Ok(arr) = serde_json::from_value::<[f32; 4]>(col.clone()) {
                spec.appearance.primary_outfit_color = arr;
            }
        }
        if let Some(acc) = patch.get("accent_color") {
            if let Ok(arr) = serde_json::from_value::<[f32; 4]>(acc.clone()) {
                spec.appearance.accent_color = arr;
            }
        }
        if let Some(accs) = patch.get("accessories") {
            if let Ok(list) = serde_json::from_value::<Vec<String>>(accs.clone()) {
                spec.appearance.accessories = list;
            }
        }

        let updated = self
            .assets
            .save_character_spec(project_id, spec, "Modified character spec")
            .await?;

        if let Some(pid) = project_id {
            if let Some(mut proj) = self.db.get_project(pid).await? {
                if let Some(ref mut ir) = proj.scene_ir {
                    ir.characters.retain(|c| c.id != updated.id);
                    ir.characters.push(updated.clone());
                    self.db.update_project_scene_ir(pid, ir, None, None).await?;
                }
            }
        }

        Ok(updated)
    }

    pub async fn upsert_environment(
        &self,
        project_id: &str,
        env: EnvironmentSpecIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        ir.environments.retain(|e| e.id != env.id);
        ir.environments.push(env.clone());
        if !ir.assets.environments.contains(&env.id) {
            ir.assets.environments.push(env.id);
        }
        self.db
            .update_project_scene_ir(
                project_id,
                &ir,
                Some(ProductionStage::EnvironmentProduction),
                None,
            )
            .await?;
        Ok(ir)
    }

    pub async fn add_shot_animation(
        &self,
        project_id: &str,
        shot_id: &str,
        anim: ShotAnimationIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        let shot = ir
            .shots
            .iter_mut()
            .find(|s| s.id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("shot {shot_id}")))?;
        shot.animation.push(anim);
        self.db
            .update_project_scene_ir(project_id, &ir, Some(ProductionStage::Animation), None)
            .await?;
        Ok(ir)
    }

    pub async fn configure_shot_camera(
        &self,
        project_id: &str,
        shot_id: &str,
        camera: CameraSpecIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        let shot = ir
            .shots
            .iter_mut()
            .find(|s| s.id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("shot {shot_id}")))?;
        shot.camera = camera;
        self.db
            .update_project_scene_ir(project_id, &ir, Some(ProductionStage::Cinematography), None)
            .await?;
        Ok(ir)
    }

    pub async fn configure_shot_lighting(
        &self,
        project_id: &str,
        shot_id: &str,
        lighting: LightingSpecIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        let shot = ir
            .shots
            .iter_mut()
            .find(|s| s.id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("shot {shot_id}")))?;
        shot.lighting = lighting;
        self.db
            .update_project_scene_ir(project_id, &ir, None, None)
            .await?;
        Ok(ir)
    }

    pub async fn add_shot_vfx(
        &self,
        project_id: &str,
        shot_id: &str,
        vfx: VfxSpecIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        let shot = ir
            .shots
            .iter_mut()
            .find(|s| s.id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("shot {shot_id}")))?;
        shot.vfx.push(vfx);
        self.db
            .update_project_scene_ir(project_id, &ir, Some(ProductionStage::VfxAndSound), None)
            .await?;
        Ok(ir)
    }

    pub async fn compile_project(&self, project_id: &str) -> Result<CompiledScene, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        let compiled = self.compile_snapshot(&ir).await?;
        self.db
            .update_project_stage(project_id, ProductionStage::SceneCompilation, "compiled")
            .await?;
        Ok(compiled)
    }

    pub async fn validate_project(
        &self,
        project_id: &str,
    ) -> Result<ValidationReport, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        Ok(validate_scene_ir(&ir))
    }

    pub async fn render_shot(
        &self,
        project_id: &str,
        shot_id: &str,
    ) -> Result<RenderJobRecord, SceneForgeError> {
        let compiled = self.compile_project(project_id).await?;
        self.scheduler.submit_shot_job(&compiled, shot_id).await
    }

    /// Inspect actual rendered artifacts for QA without fabricating AI visual analysis (PRD 19.2).
    pub async fn inspect_render_artifacts(
        &self,
        project_id: &str,
        shot_id: Option<&str>,
    ) -> Result<Vec<QaFinding>, SceneForgeError> {
        let mut jobs = self.db.list_render_jobs(Some(project_id)).await?;
        jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let mut seen_shots = std::collections::HashSet::new();
        let mut findings = Vec::new();
        for job in jobs {
            if let Some(target_shot) = shot_id {
                if job.shot_id != target_shot {
                    continue;
                }
            }
            let frames = self.db.list_render_frames(&job.id).await?;
            let missing_or_failed: Vec<u32> = frames
                .iter()
                .filter(|f| f.status != "COMPLETED")
                .map(|f| f.frame_number)
                .collect();
            let frame_paths: Vec<String> = frames
                .iter()
                .filter_map(|f| f.storage_path.clone())
                .collect();

            if !missing_or_failed.is_empty() {
                findings.push(QaFinding {
                    shot_id: job.shot_id.clone(),
                    issue: "incomplete_or_failed_frames".into(),
                    severity: "high".into(),
                    details: format!(
                        "Job {} has {} uncompleted frames: {:?}",
                        job.id,
                        missing_or_failed.len(),
                        missing_or_failed
                    ),
                    suggested_operation: Some(serde_json::json!({
                        "type": "retry_failed_frames",
                        "job_id": job.id
                    })),
                    inspected_frames: frame_paths,
                });
                continue;
            }
            if job.status != "COMPLETED" || !seen_shots.insert(job.shot_id.clone()) {
                // inspect only the newest completed job per shot
                continue;
            }

            // Measured image QA on the stored frames.
            let mut abs_frames: Vec<std::path::PathBuf> = Vec::new();
            for rel in &frame_paths {
                if let Ok(p) = self.storage.resolve_safe(rel) {
                    abs_frames.push(p);
                }
            }
            abs_frames.sort();
            let shot = job.shot_id.clone();
            let image_findings = tokio::task::spawn_blocking(move || {
                crate::visual_qa::analyse_shot_frames(&shot, &abs_frames, 24)
            })
            .await
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
            findings.extend(image_findings);

            // Geometric scene QA measured inside Blender by the worker.
            let qa_rel = format!("projects/{}/renders/{}/qa_scene.json", project_id, job.shot_id);
            if let Ok(qa_abs) = self.storage.resolve_safe(&qa_rel) {
                if let Ok(raw) = tokio::fs::read(&qa_abs).await {
                    if let Ok(report) = serde_json::from_slice::<serde_json::Value>(&raw) {
                        findings.extend(crate::visual_qa::findings_from_scene_report(&job.shot_id, &report));
                    }
                }
            }
        }
        Ok(findings)
    }

    pub async fn assemble_video(
        &self,
        project_id: &str,
        format: &str,
    ) -> Result<ExportResult, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        // Prefer renders whose dependency hash matches the current compiled
        // shot so revisions never assemble stale frames.
        let compiled = self.compiler.compile(&ir).await?;
        let expected: std::collections::HashMap<String, String> = compiled
            .shots
            .iter()
            .map(|s| (s.shot_id.clone(), s.dependency_hash.clone()))
            .collect();
        let result = assemble_project_video(
            &self.db,
            &self.storage,
            &self.ffmpeg,
            project_id,
            &ir,
            format,
            Some(&expected),
        )
        .await?;
        self.db
            .update_project_stage(project_id, ProductionStage::Delivered, "delivered")
            .await?;
        Ok(result)
    }

    pub async fn register_worker(
        &self,
        req: WorkerRegistrationRequest,
    ) -> Result<WorkerRegistrationResponse, SceneForgeError> {
        register_worker(&self.db, req).await
    }

    pub async fn list_workers(&self) -> Result<Vec<WorkerRecord>, SceneForgeError> {
        self.db.list_workers().await
    }

    pub async fn get_job_status(
        &self,
        job_id: &str,
    ) -> Result<(RenderJobRecord, Vec<RenderFrameRecord>), SceneForgeError> {
        let job = self
            .db
            .get_render_job(job_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("render job {job_id}")))?;
        let frames = self.db.list_render_frames(job_id).await?;
        Ok((job, frames))
    }

    pub async fn retry_failed_frames(
        &self,
        job_id: &str,
    ) -> Result<(RenderJobRecord, Vec<u32>), SceneForgeError> {
        self.scheduler.retry_failed_frames(job_id).await
    }

    /// Compile and persist an immutable, content-addressed SceneIR snapshot
    /// (`projects/<id>/sceneir/<hash>.json` + `current.json`) so every compiled
    /// production is reproducible (PRD 8 & 21.2).
    /// Switch an existing production between 16:9 landscape and 9:16 portrait.
    /// Every shot's dependency hash changes, so all shots re-render.
    pub async fn set_video_format(
        &self,
        project_id: &str,
        format: VideoFormat,
    ) -> Result<SceneIR, SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let mut ir = proj
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))?;
        ir.project.resolution = format.resolution();
        if ir.project.dimension != ProductionDimension::Mode3d {
            let chars = ir.characters.clone();
            let envs = ir.environments.clone();
            let with_bg = ir.project.dimension == ProductionDimension::Mode2d;
            let fps = ir.project.fps;
            for shot in ir.shots.iter_mut() {
                if let Some(env) = envs.iter().find(|e| e.id == shot.environment) {
                    shot.layers_2d = build_shot_2d_layers(shot, &chars, env, with_bg, fps, format.is_portrait());
                }
            }
        }
        self.db
            .update_project_scene_ir(project_id, &ir, None, None)
            .await?;
        self.compile_snapshot(&ir).await?;
        Ok(ir)
    }

    pub async fn compile_snapshot(&self, ir: &SceneIR) -> Result<CompiledScene, SceneForgeError> {
        let compiled = self.compiler.compile(ir).await?;
        if let Err(e) = self.persist_scene_ir(ir).await {
            tracing::warn!(error = %e, project_id = %ir.project_id, "failed to persist SceneIR snapshot");
        }
        Ok(compiled)
    }

    async fn persist_scene_ir(&self, ir: &SceneIR) -> Result<(), SceneForgeError> {
        let dir = self.storage.ensure_project_dirs(&ir.project_id).await?.join("sceneir");
        let hash = ir
            .canonical_hash()
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let bytes = serde_json::to_vec_pretty(ir)
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let snap = dir.join(format!("{hash}.json"));
        if !tokio::fs::try_exists(&snap).await.unwrap_or(false) {
            self.storage.write_atomic(&snap, &bytes).await?;
        }
        self.storage.write_atomic(&dir.join("current.json"), &bytes).await
    }

    /// Stages that still need human approval for the project's execution mode (PRD 5.5).
    pub async fn pending_approvals(
        &self,
        project_id: &str,
        mode: ExecutionMode,
    ) -> Result<Vec<String>, SceneForgeError> {
        let required: &[&str] = match mode {
            ExecutionMode::Autonomous => &[],
            ExecutionMode::ReviewFirst => &["final_rendering"],
            ExecutionMode::Supervised => &[
                "storyboard_and_shot_planning",
                "preview_and_inspection",
                "final_rendering",
            ],
        };
        if required.is_empty() {
            return Ok(vec![]);
        }
        let approvals = self.db.list_approvals(project_id).await?;
        Ok(required
            .iter()
            .filter(|stage| {
                // The latest decision for a stage wins.
                !approvals
                    .iter()
                    .rev()
                    .find(|a| a.stage == **stage)
                    .map(|a| a.approved)
                    .unwrap_or(false)
            })
            .map(|s| s.to_string())
            .collect())
    }

    pub async fn get_project_resources(
        &self,
        project_id: &str,
    ) -> Result<(ProjectRecord, Vec<ArtifactRecord>, AssetManifest), SceneForgeError> {
        let proj = self
            .db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?;
        let artifacts = self.db.list_artifacts(project_id, None).await?;
        let manifest = match &proj.scene_ir {
            Some(ir) => self.assets.project_manifest(ir).await?,
            None => AssetManifest {
                project_id: project_id.to_string(),
                generated_at: Utc::now(),
                assets: vec![],
            },
        };
        Ok((proj, artifacts, manifest))
    }
}

/// Generate deterministic 2D layers for a shot (PRD 15): a painted background
/// (pure 2D only) plus one parented cutout puppet per animated character.
pub fn build_shot_2d_layers(
    shot: &ShotSpecIR,
    characters: &[CharacterSpecIR],
    env: &EnvironmentSpecIR,
    include_background: bool,
    fps: u32,
    portrait: bool,
) -> Vec<sceneforge_core::scene_ir::Layer2dSpecIR> {
    use sceneforge_assets::cutout2d::{build_background_2d, build_cutout_character, CutoutPlacement};

    let mut layers = Vec::new();
    if include_background {
        layers.extend(build_background_2d(env, &shot.id));
    }
    let n = shot.characters.len().max(1) as f32;
    for (i, cid) in shot.characters.iter().enumerate() {
        let Some(spec) = characters.iter().find(|c| &c.id == cid) else {
            continue;
        };
        let anim = shot.animation.iter().find(|a| &a.character_id == cid);
        // Spread the cast across the frame when no explicit positions exist.
        // Vertical frames are ~4 units wide, landscape ~10: spread the cast to fit.
        let (spread, limit) = if portrait { (1.1f32, 1.6f32) } else { (2.0f32, 4.2f32) };
        let default_x = if n <= 1.0 { 0.0 } else { -spread + 2.0 * spread * i as f32 / (n - 1.0) };
        let start = anim.and_then(|a| a.start_position).unwrap_or(spec.initial_position);
        let end = anim.and_then(|a| a.end_position).unwrap_or(start);
        let to_x = |v: [f32; 3]| if v == [0.0, 0.0, 0.0] { default_x } else { v[0].clamp(-limit, limit) };
        let placement = CutoutPlacement {
            shot_id: &shot.id,
            action: anim.map(|a| a.action.as_str()).unwrap_or("idle"),
            expression: anim
                .and_then(|a| a.expression.as_deref())
                .unwrap_or(spec.default_expression.as_str()),
            frames: shot.duration_frames.max(1),
            x_start: to_x(start),
            x_end: to_x(end),
            // 3D depth (y) maps to 2D layer depth; keeps background giants behind.
            depth: (start[1].max(0.0) * 0.5).min(9.0) + i as f32 * 0.2,
            mouth_cues: shot
                .dialogue
                .iter()
                .filter(|d| &d.character_id == cid)
                .flat_map(|d| {
                    d.mouth_cues.iter().map(move |c| {
                        (
                            d.start_frame_offset + (c.start_sec * fps.max(1) as f32).round() as u32,
                            c.shape.clone(),
                        )
                    })
                })
                .collect(),
        };
        layers.extend(build_cutout_character(spec, &placement));
    }
    layers
}
