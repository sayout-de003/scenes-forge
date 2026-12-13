//! Production-quality upgrades: real assets, rigged characters, dialogue
//! (local TTS + lip-sync) and automatic photoreal environment dressing.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use sceneforge_assets::{
    bundles::manifest_of,
    sources::{
        import_from_urls, import_local_files, polyhaven_import, polyhaven_search, ImportLicense,
        PolyHavenHit, PolyHavenType,
    },
};
use sceneforge_core::{
    assets::{AssetKind, AssetRecord},
    project::ProductionStage,
    scene_ir::{
        CharacterModelIR, DialogueLineIR, HdriIR, ModelRefIR, MouthCueIR, ProductionDimension,
        RenderProfile, ScatterIR, SceneIR, SubtitleCueIR, TextureSetIR,
    },
    timeline::resolve_timeline,
    SceneForgeError,
};
use sceneforge_media::voice;

use crate::engine::{build_shot_2d_layers, ProductionEngine};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RealismReport {
    pub scene_ir: SceneIR,
    pub imported_assets: Vec<String>,
    pub changes: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DialogueReport {
    pub scene_ir: SceneIR,
    pub prepared_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub tools: voice::VoiceToolsStatus,
}

/// Search terms per environment category: (hdri, ground texture, scatter models).
fn env_terms(category: &str, preset: &str) -> (String, &'static str, Vec<(&'static str, u32, f32, f32)>) {
    let c = format!("{} {}", category, preset).to_lowercase();
    let time = if c.contains("night") || c.contains("moon") {
        " night"
    } else if c.contains("sunset") || c.contains("golden") || c.contains("dusk") {
        " sunset"
    } else if c.contains("overcast") || c.contains("storm") || c.contains("rain") {
        " overcast"
    } else {
        ""
    };
    if c.contains("forest") || c.contains("jungle") || c.contains("wood") {
        (format!("forest{time}"), "forest ground", vec![("tree", 16, 0.8, 1.3), ("rock", 14, 0.6, 1.6), ("fern plant", 30, 0.7, 1.3)])
    } else if c.contains("desert") || c.contains("dune") {
        (format!("desert{time}"), "sand", vec![("rock", 18, 0.6, 2.2)])
    } else if c.contains("beach") || c.contains("coast") || c.contains("ocean") {
        (format!("beach{time}"), "sand", vec![("rock", 10, 0.6, 1.8)])
    } else if c.contains("snow") || c.contains("mountain") || c.contains("winter") {
        (format!("snow mountain{time}"), "snow", vec![("rock", 16, 0.8, 2.0), ("tree", 8, 0.8, 1.2)])
    } else if c.contains("city") || c.contains("urban") || c.contains("street") {
        (format!("urban street{time}"), "asphalt", vec![])
    } else if c.contains("interior") || c.contains("room") || c.contains("indoor") || c.contains("studio") {
        ("interior".to_string(), "wood floor", vec![])
    } else if c.contains("field") || c.contains("meadow") || c.contains("grass") {
        (format!("field{time}"), "grass", vec![("rock", 8, 0.5, 1.2), ("tree", 6, 0.9, 1.3)])
    } else {
        (format!("outdoor{time}"), "ground", vec![("rock", 12, 0.6, 1.6)])
    }
}

/// Only files placed in `<storage>/uploads/` may be imported from the server's disk.
fn upload_path(storage_root: &std::path::Path, rel: &str) -> Result<PathBuf, SceneForgeError> {
    let uploads = storage_root.join("uploads");
    let rel_clean = sceneforge_assets::bundles::safe_relative(rel)?;
    let p = uploads.join(rel_clean);
    let canon_root = std::fs::canonicalize(&uploads)
        .map_err(|_| SceneForgeError::Validation(format!("upload directory {} does not exist", uploads.display())))?;
    let canon = std::fs::canonicalize(&p)
        .map_err(|_| SceneForgeError::NotFound(format!("uploaded file {rel}")))?;
    if !canon.starts_with(&canon_root) {
        return Err(SceneForgeError::Validation(format!("{rel} escapes the uploads directory")));
    }
    Ok(canon)
}

impl ProductionEngine {
    async fn load_ir(&self, project_id: &str) -> Result<SceneIR, SceneForgeError> {
        self.db
            .get_project(project_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("project {project_id}")))?
            .scene_ir
            .ok_or_else(|| SceneForgeError::Validation("project has no SceneIR".into()))
    }

    async fn save_ir(&self, project_id: &str, ir: &SceneIR, stage: ProductionStage) -> Result<(), SceneForgeError> {
        self.db.update_project_scene_ir(project_id, ir, Some(stage), None).await?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Asset sources
    // ------------------------------------------------------------------

    pub async fn search_polyhaven(
        &self,
        asset_type: PolyHavenType,
        query: &str,
        limit: usize,
    ) -> Result<Vec<PolyHavenHit>, SceneForgeError> {
        polyhaven_search(asset_type, query, limit.clamp(1, 50)).await
    }

    pub async fn import_polyhaven(
        &self,
        asset_type: PolyHavenType,
        id: &str,
        resolution: &str,
    ) -> Result<AssetRecord, SceneForgeError> {
        polyhaven_import(&self.db, &self.storage, asset_type, id, resolution).await
    }

    pub async fn import_urls(
        &self,
        name: &str,
        kind: AssetKind,
        urls: &[String],
        license: ImportLicense,
        tags: Vec<String>,
    ) -> Result<AssetRecord, SceneForgeError> {
        import_from_urls(&self.db, &self.storage, name, kind, urls, license, tags).await
    }

    pub async fn import_uploaded_files(
        &self,
        name: &str,
        kind: AssetKind,
        files: &[String],
        license: ImportLicense,
        tags: Vec<String>,
    ) -> Result<AssetRecord, SceneForgeError> {
        let root = self.storage.root().to_path_buf();
        let paths = files
            .iter()
            .map(|f| upload_path(&root, f))
            .collect::<Result<Vec<_>, _>>()?;
        import_local_files(&self.db, &self.storage, name, kind, &paths, license, tags).await
    }

    // ------------------------------------------------------------------
    // Characters
    // ------------------------------------------------------------------

    pub async fn assign_character_model(
        &self,
        project_id: &str,
        character_id: &str,
        model: CharacterModelIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let asset = self
            .db
            .get_asset(&model.asset_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("asset {}", model.asset_id)))?;
        let manifest = manifest_of(&asset).ok_or_else(|| {
            SceneForgeError::Validation(format!("asset {} is not a downloadable file bundle", model.asset_id))
        })?;
        if let Some(entry) = &model.entry {
            if !manifest.files.iter().any(|f| &f.path == entry) {
                return Err(SceneForgeError::Validation(format!("entry {entry} is not in bundle {}", model.asset_id)));
            }
        } else if manifest.entry.is_none() {
            return Err(SceneForgeError::Validation(format!(
                "bundle {} has no model entry; pass `entry`",
                model.asset_id
            )));
        }
        let mut ir = self.load_ir(project_id).await?;
        let ch = ir
            .characters
            .iter_mut()
            .find(|c| c.id == character_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("character {character_id}")))?;
        ch.model = Some(model);
        ch.version += 1;
        self.save_ir(project_id, &ir, ProductionStage::CharacterAndAssetProduction).await?;
        Ok(ir)
    }

    pub async fn assign_environment_scene(
        &self,
        project_id: &str,
        environment_id: &str,
        scene_model: sceneforge_core::scene_ir::ModelRefIR,
    ) -> Result<SceneIR, SceneForgeError> {
        let asset = self
            .db
            .get_asset(&scene_model.asset_id)
            .await?
            .ok_or_else(|| SceneForgeError::NotFound(format!("asset {}", scene_model.asset_id)))?;
        let manifest = manifest_of(&asset).ok_or_else(|| {
            SceneForgeError::Validation(format!("asset {} is not a downloadable file bundle", scene_model.asset_id))
        })?;
        if let Some(entry) = &scene_model.entry {
            if !manifest.files.iter().any(|f| &f.path == entry) {
                return Err(SceneForgeError::Validation(format!("entry {entry} is not in bundle {}", scene_model.asset_id)));
            }
        } else if manifest.entry.is_none() {
            return Err(SceneForgeError::Validation(format!(
                "bundle {} has no model entry; pass `entry`",
                scene_model.asset_id
            )));
        }
        let mut ir = self.load_ir(project_id).await?;
        let env = ir
            .environments
            .iter_mut()
            .find(|e| e.id == environment_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("environment {environment_id}")))?;
        env.scene_model = Some(scene_model);
        self.save_ir(project_id, &ir, ProductionStage::EnvironmentProduction).await?;
        Ok(ir)
    }

    pub async fn add_audio_track(
        &self,
        project_id: &str,
        track: sceneforge_core::scene_ir::AudioTrackIR,
        replace_existing: bool,
    ) -> Result<SceneIR, SceneForgeError> {
        if let Some(ref aid) = track.audio_asset_id {
            self.db
                .get_asset(aid)
                .await?
                .ok_or_else(|| SceneForgeError::NotFound(format!("audio asset {aid}")))?;
        }
        let mut ir = self.load_ir(project_id).await?;
        if replace_existing {
            ir.audio.clear();
        } else {
            ir.audio.retain(|t| t.id != track.id);
        }
        ir.audio.push(track);
        self.save_ir(project_id, &ir, ProductionStage::VfxAndSound).await?;
        Ok(ir)
    }

    // ------------------------------------------------------------------
    // Dialogue
    // ------------------------------------------------------------------

    pub async fn add_dialogue(
        &self,
        project_id: &str,
        shot_id: &str,
        line: DialogueLineIR,
    ) -> Result<SceneIR, SceneForgeError> {
        if line.text.trim().is_empty() || line.text.chars().count() > 2000 {
            return Err(SceneForgeError::Validation("dialogue text must be 1..=2000 characters".into()));
        }
        let mut ir = self.load_ir(project_id).await?;
        if !ir.characters.iter().any(|c| c.id == line.character_id) {
            return Err(SceneForgeError::NotFound(format!("character {}", line.character_id)));
        }
        let shot = ir
            .shots
            .iter_mut()
            .find(|s| s.id == shot_id)
            .ok_or_else(|| SceneForgeError::NotFound(format!("shot {shot_id}")))?;
        if !shot.characters.contains(&line.character_id) {
            shot.characters.push(line.character_id.clone());
        }
        shot.dialogue.retain(|d| d.id != line.id);
        shot.dialogue.push(line);
        shot.dialogue.sort_by_key(|d| d.start_frame_offset);
        self.save_ir(project_id, &ir, ProductionStage::VfxAndSound).await?;
        Ok(ir)
    }

    /// Synthesize missing dialogue audio (Piper), compute lip-sync (Rhubarb,
    /// amplitude fallback), write subtitles and refresh 2D mouth animation.
    pub async fn prepare_dialogue(
        &self,
        project_id: &str,
        shot_id: Option<&str>,
        force: bool,
    ) -> Result<DialogueReport, SceneForgeError> {
        let mut ir = self.load_ir(project_id).await?;
        let tools = voice::voice_tools_status().await;
        let fps = ir.project.fps.max(1);
        let mut warnings = Vec::new();
        let mut prepared = Vec::new();
        let proj_dir = self.storage.project_dir(project_id)?;

        for shot in ir.shots.iter_mut() {
            if shot_id.is_some_and(|s| s != shot.id) {
                continue;
            }
            let sid = shot.id.clone();
            let dur = shot.duration_frames;
            for line in shot.dialogue.iter_mut() {
                if !force && line.audio_path.is_some() && !line.mouth_cues.is_empty() {
                    continue;
                }
                let line_id = sceneforge_storage::filesystem::sanitize_segment(&line.id)?;
                // 1. audio: recorded asset, else local TTS
                let rel = if let Some(aid) = &line.audio_asset_id {
                    let asset = self
                        .db
                        .get_asset(aid)
                        .await?
                        .ok_or_else(|| SceneForgeError::NotFound(format!("audio asset {aid}")))?;
                    let m = manifest_of(&asset)
                        .ok_or_else(|| SceneForgeError::Validation(format!("asset {aid} is not a bundle")))?;
                    let entry = m
                        .entry
                        .clone()
                        .or_else(|| m.files.iter().find(|f| f.path.ends_with(".wav")).map(|f| f.path.clone()))
                        .ok_or_else(|| SceneForgeError::Validation(format!("asset {aid} has no WAV")))?;
                    format!("{}/{}", asset.storage_path.trim_end_matches('/'), entry)
                } else if tools.qwen_tts_mlx.is_some() {
                    let speaker = voice::resolve_qwen_speaker(line.voice.as_deref(), &line.character_id);
                    let rel = format!("projects/{project_id}/audio/dialogue/{sid}_{line_id}.wav");
                    let abs = proj_dir.join(format!("audio/dialogue/{sid}_{line_id}.wav"));
                    match voice::synthesize_speech_qwen(
                        &line.text,
                        &speaker,
                        line.emotion.as_deref(),
                        &abs,
                    )
                    .await
                    {
                        Ok(_) => {
                            line.voice = Some(speaker);
                            rel
                        }
                        Err(e) => {
                            warnings.push(format!("{sid}/{}: Qwen3-TTS failed: {e}", line.id));
                            continue;
                        }
                    }
                } else {
                    let Some(voice_name) = voice::resolve_voice(line.voice.as_deref(), &line.character_id) else {
                        warnings.push(format!(
                            "{sid}/{}: neither Qwen3-TTS (mlx-audio) nor Piper voice installed; line left silent",
                            line.id
                        ));
                        continue;
                    };
                    let rel = format!("projects/{project_id}/audio/dialogue/{sid}_{line_id}.wav");
                    let abs = proj_dir.join(format!("audio/dialogue/{sid}_{line_id}.wav"));
                    match voice::synthesize_speech(&line.text, &voice_name, &abs).await {
                        Ok(_) => {
                            line.voice = Some(voice_name);
                            rel
                        }
                        Err(e) => {
                            warnings.push(format!("{sid}/{}: TTS failed: {e}", line.id));
                            continue;
                        }
                    }
                };
                let abs = self.storage.resolve_safe(&rel)?;
                let duration = match voice::wav_duration_sec(&abs).await {
                    Ok(d) => d,
                    Err(e) => {
                        warnings.push(format!("{sid}/{}: {e}", line.id));
                        continue;
                    }
                };
                // 2. lip-sync
                let cues = match voice::lipsync_cues(&abs, Some(&line.text)).await {
                    Ok(c) if !c.is_empty() => c,
                    other => {
                        if let Err(e) = other {
                            warnings.push(format!("{sid}/{}: Rhubarb unavailable ({e}); using amplitude lip-sync", line.id));
                        }
                        voice::amplitude_cues(&abs).await.unwrap_or_default()
                    }
                };
                let end_frame = line.start_frame_offset + (duration * fps as f32).ceil() as u32;
                if end_frame > dur {
                    warnings.push(format!(
                        "{sid}/{}: line runs {} frames past the end of the shot; extend the shot or move the line",
                        line.id,
                        end_frame - dur
                    ));
                }
                line.audio_path = Some(rel);
                line.duration_sec = Some(duration);
                line.mouth_cues = cues
                    .into_iter()
                    .map(|c| MouthCueIR { start_sec: c.start_sec, end_sec: c.end_sec, shape: c.shape })
                    .collect();
                prepared.push(format!("{sid}/{}", line.id));
            }
        }

        // Subtitles from all voiced lines.
        let spans = resolve_timeline(&ir);
        let mut subs = Vec::new();
        for shot in &ir.shots {
            let base = spans.iter().find(|s| s.shot_id == shot.id).map(|s| s.start_sec).unwrap_or(0.0) as f32;
            for line in &shot.dialogue {
                let start = base + line.start_frame_offset as f32 / fps as f32;
                let end = start + line.duration_sec.unwrap_or(line.text.split_whitespace().count() as f32 * 0.4 + 0.6);
                subs.push((start, end, line.text.clone()));
            }
        }
        if !subs.is_empty() {
            subs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            ir.subtitles = subs
                .into_iter()
                .enumerate()
                .map(|(i, (s, e, t))| SubtitleCueIR { index: i as u32 + 1, start_sec: s, end_sec: e, text: t })
                .collect();
        }

        // 2D productions: regenerate cutout layers so mouths follow the cues.
        if ir.project.dimension != ProductionDimension::Mode3d {
            let chars = ir.characters.clone();
            let envs = ir.environments.clone();
            let with_bg = ir.project.dimension == ProductionDimension::Mode2d;
            let portrait = sceneforge_core::scene_ir::VideoFormat::of_resolution(ir.project.resolution).is_portrait();
            for shot in ir.shots.iter_mut() {
                if shot.dialogue.is_empty() || shot_id.is_some_and(|s| s != shot.id) {
                    continue;
                }
                if let Some(env) = envs.iter().find(|e| e.id == shot.environment) {
                    shot.layers_2d = build_shot_2d_layers(shot, &chars, env, with_bg, fps, portrait);
                }
            }
        }

        self.save_ir(project_id, &ir, ProductionStage::VfxAndSound).await?;
        Ok(DialogueReport { scene_ir: ir, prepared_lines: prepared, warnings, tools })
    }

    // ------------------------------------------------------------------
    // Automatic photoreal dressing
    // ------------------------------------------------------------------

    /// For every environment: pick and import a matching Poly Haven HDRI,
    /// PBR ground texture set and scan-quality scatter models; switch the
    /// render profile to path-traced quality if requested.
    pub async fn enhance_production_realism(
        &self,
        project_id: &str,
        render_profile: Option<RenderProfile>,
        scatter_density: f32,
        include_models: bool,
    ) -> Result<RealismReport, SceneForgeError> {
        let mut ir = self.load_ir(project_id).await?;
        let mut imported = Vec::new();
        let mut changes = Vec::new();
        let mut warnings = Vec::new();
        if let Some(p) = render_profile {
            ir.project.render_profile = p;
            changes.push(format!("render profile -> {p:?}"));
        }
        let cinematic = matches!(ir.project.render_profile, RenderProfile::Cinematic);
        let fast = matches!(ir.project.render_profile, RenderProfile::FastCpu);
        let hdri_res = if cinematic { "4k" } else if fast { "1k" } else { "2k" };
        let tex_res = if fast { "1k" } else { "2k" };
        let density = scatter_density.clamp(0.0, 3.0);

        for env in ir.environments.iter_mut() {
            let (hdri_q, tex_q, models) = env_terms(&env.category, &env.preset);

            if env.hdri.is_none() {
                match self.first_import(PolyHavenType::Hdris, &hdri_q, hdri_res).await {
                    Ok(Some(a)) => {
                        env.hdri = Some(HdriIR { asset_id: a.id.clone(), entry: None, strength: 1.0, rotation_deg: 0.0 });
                        changes.push(format!("{}: HDRI {}", env.id, a.id));
                        imported.push(a.id);
                    }
                    Ok(None) => warnings.push(format!("{}: no HDRI matched '{hdri_q}'", env.id)),
                    Err(e) => warnings.push(format!("{}: HDRI import failed: {e}", env.id)),
                }
            }
            if env.ground_material.is_none() {
                match self.first_import(PolyHavenType::Textures, tex_q, tex_res).await {
                    Ok(Some(a)) => {
                        env.ground_material = Some(TextureSetIR { asset_id: a.id.clone(), scale: 12.0 });
                        changes.push(format!("{}: ground texture {}", env.id, a.id));
                        imported.push(a.id);
                    }
                    Ok(None) => warnings.push(format!("{}: no texture matched '{tex_q}'", env.id)),
                    Err(e) => warnings.push(format!("{}: texture import failed: {e}", env.id)),
                }
            }
            if include_models && env.scatter.is_empty() && density > 0.0 {
                for (i, (q, count, lo, hi)) in models.iter().enumerate() {
                    match self.first_import(PolyHavenType::Models, q, "1k").await {
                        Ok(Some(a)) => {
                            let n = ((*count as f32) * density * env.vegetation_density.clamp(0.2, 2.0)).round() as u32;
                            if n == 0 {
                                continue;
                            }
                            env.scatter.push(ScatterIR {
                                model: ModelRefIR { asset_id: a.id.clone(), entry: None },
                                count: n,
                                min_scale: *lo,
                                max_scale: *hi,
                                area: [-18.0, -2.0, 18.0, 28.0],
                                clear_radius: 3.0,
                                seed_offset: i as u64 * 97,
                            });
                            changes.push(format!("{}: scatter {n}× {}", env.id, a.id));
                            imported.push(a.id);
                        }
                        Ok(None) => warnings.push(format!("{}: no model matched '{q}'", env.id)),
                        Err(e) => warnings.push(format!("{}: model import failed: {e}", env.id)),
                    }
                }
            }
        }

        for ch in &ir.characters {
            if ch.model.is_none() {
                warnings.push(format!(
                    "character {} still uses the procedural stand-in; import a rigged GLB/FBX (e.g. Mixamo, Ready Player Me, Character Creator, MPFB) and call assign_character_model",
                    ch.id
                ));
            }
        }
        imported.sort();
        imported.dedup();
        self.save_ir(project_id, &ir, ProductionStage::EnvironmentProduction).await?;
        Ok(RealismReport { scene_ir: ir, imported_assets: imported, changes, warnings })
    }

    async fn first_import(
        &self,
        t: PolyHavenType,
        query: &str,
        res: &str,
    ) -> Result<Option<AssetRecord>, SceneForgeError> {
        let hits = polyhaven_search(t, query, 5).await?;
        let Some(hit) = hits.into_iter().find(|h| h.score > 0) else {
            return Ok(None);
        };
        Ok(Some(polyhaven_import(&self.db, &self.storage, t, &hit.id, res).await?))
    }
}
