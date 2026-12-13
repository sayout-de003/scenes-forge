use std::path::PathBuf;

use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use sceneforge_core::{scene_ir::SceneIR, timeline::resolve_timeline, SceneForgeError};
use sceneforge_storage::{artifacts::ArtifactRecord, sha256_file, Database, StorageLayout};

use crate::{
    audio::synthesize_ambient_wav,
    ffmpeg::{FfmpegRunner, MediaProbeResult, MixInput},
    subtitles::write_srt_file,
};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportResult {
    pub project_id: String,
    pub video_artifact: ArtifactRecord,
    pub scene_ir_artifact: ArtifactRecord,
    pub manifest_artifact: ArtifactRecord,
    pub frame_count: usize,
    pub probe: MediaProbeResult,
}

/// Assemble all rendered shot frames, audio, subtitles, SceneIR, and manifest into final deliverables.
pub async fn assemble_project_video(
    db: &Database,
    storage: &StorageLayout,
    ffmpeg: &FfmpegRunner,
    project_id: &str,
    scene: &SceneIR,
    format: &str,
    expected_hashes: Option<&std::collections::HashMap<String, String>>,
) -> Result<ExportResult, SceneForgeError> {
    storage.ensure_project_dirs(project_id).await?;
    let spans = resolve_timeline(scene);
    let jobs = db.list_render_jobs(Some(project_id)).await?;

    let mut ordered_frames: Vec<PathBuf> = Vec::new();
    let mut blend_paths: Vec<String> = Vec::new();

    for span in &spans {
        // Jobs are ordered newest-first; prefer a COMPLETED job whose dependency
        // hash matches the current compiled shot, else the newest COMPLETED one.
        let expected = expected_hashes.and_then(|m| m.get(&span.shot_id));
        let shot_job = expected
            .and_then(|h| {
                jobs.iter().find(|j| {
                    j.shot_id == span.shot_id && j.status == "COMPLETED" && &j.compiled_scene_hash == h
                })
            })
            .or_else(|| {
                if expected.is_some() {
                    tracing::warn!(shot_id = %span.shot_id, "no render matches current shot hash; using newest completed render");
                }
                jobs.iter()
                    .find(|j| j.shot_id == span.shot_id && j.status == "COMPLETED")
            })
            .ok_or_else(|| {
                SceneForgeError::Media(format!(
                    "shot '{}' does not have a COMPLETED render job",
                    span.shot_id
                ))
            })?;

        if let Some(ref bid) = shot_job.blend_artifact_id {
            if let Ok(Some(bart)) = db.get_artifact(bid).await {
                blend_paths.push(bart.storage_path);
            }
        }

        // Speed profiles render every Nth frame: hold each one N times so
        // shot timing (and audio/lip-sync alignment) stays exact.
        let step = sceneforge_core::scene_ir::RenderProfile::frame_step_for(&shot_job.render_profile);
        let shot_end = shot_job.frame_end;
        let frames = db.list_render_frames(&shot_job.id).await?;
        for f in frames {
            if f.status != "COMPLETED" {
                return Err(SceneForgeError::Media(format!(
                    "shot '{}' frame {} is not COMPLETED",
                    span.shot_id, f.frame_number
                )));
            }
            let rel = f.storage_path.ok_or_else(|| {
                SceneForgeError::Media(format!(
                    "shot '{}' frame {} missing storage_path",
                    span.shot_id, f.frame_number
                ))
            })?;
            let abs = storage.resolve_safe(&rel)?;
            let hold = step.min(shot_end.saturating_sub(f.frame_number) + 1).max(1);
            for _ in 0..hold {
                ordered_frames.push(abs.clone());
            }
        }
    }

    let proj_dir = storage.project_dir(project_id)?;
    let fps = scene.project.fps.max(1);
    let total_duration_sec = ordered_frames.len() as f32 / fps as f32;

    // Build the soundtrack: every music/ambience/SFX track at its offset,
    // plus every dialogue line placed at its shot start + line offset.
    let resolve_audio = |src: &str| -> Option<PathBuf> {
        let p = PathBuf::from(src);
        if p.is_absolute() && p.exists() {
            return Some(p);
        }
        storage.resolve_safe(src).ok().filter(|pp| pp.exists())
    };
    let mut mix_inputs: Vec<MixInput> = Vec::new();
    for (ti, track) in scene.audio.iter().enumerate() {
        let mut path = track.source_path.as_deref().and_then(resolve_audio);
        if path.is_none() {
            if let Some(aid) = &track.audio_asset_id {
                if let Some(asset) = db.get_asset(aid).await? {
                    let b = asset.metadata.get("bundle").cloned().unwrap_or_default();
                    let entry = b.get("entry").and_then(|e| e.as_str()).map(String::from).or_else(|| {
                        b.get("files")
                            .and_then(|f| f.as_array())
                            .and_then(|arr| arr.first())
                            .and_then(|v| v.get("path"))
                            .and_then(|p| p.as_str())
                            .map(String::from)
                    });
                    if let Some(e) = entry {
                        let rel = format!("{}/{}", asset.storage_path.trim_end_matches('/'), e);
                        path = storage.resolve_safe(&rel).ok().filter(|p| p.exists());
                    }
                }
            }
        }
        let path = match path {
            Some(p) => Some(p),
            None if track.source_path.is_none() && track.audio_asset_id.is_none() => {
                let wav = proj_dir.join(format!("audio/score_{ti}.wav"));
                let mood = track.procedural_mood.as_deref().unwrap_or(&scene.project.style);
                synthesize_ambient_wav(&wav, total_duration_sec, mood).await?;
                Some(wav)
            }
            None => {
                tracing::warn!(track = %track.id, "audio track source missing; skipped");
                None
            }
        };
        if let Some(path) = path {
            let k = track.kind.to_lowercase();
            mix_inputs.push(MixInput {
                path,
                start_sec: track.start_time_sec as f64,
                volume: track.volume,
                is_music: k.contains("music") || k.contains("score") || k.contains("ambien"),
            });
        }
    }
    if scene.audio.is_empty() {
        // No soundtrack declared: synthesize an ambient score under the dialogue.
        let wav = proj_dir.join("audio/ambient_score.wav");
        synthesize_ambient_wav(&wav, total_duration_sec, &scene.project.style).await?;
        mix_inputs.push(MixInput { path: wav, start_sec: 0.0, volume: 0.8, is_music: true });
    }
    let shot_start: std::collections::HashMap<&str, f64> =
        spans.iter().map(|s| (s.shot_id.as_str(), s.start_sec)).collect();
    for shot in &scene.shots {
        for line in &shot.dialogue {
            if let Some(path) = line.audio_path.as_deref().and_then(resolve_audio) {
                let base = shot_start.get(shot.id.as_str()).copied().unwrap_or(0.0);
                mix_inputs.push(MixInput {
                    path,
                    start_sec: base + line.start_frame_offset as f64 / fps as f64,
                    volume: 1.0,
                    is_music: false,
                });
            }
        }
    }
    if mix_inputs.is_empty() {
        let wav = proj_dir.join("audio/ambient_score.wav");
        synthesize_ambient_wav(&wav, total_duration_sec, &scene.project.style).await?;
        mix_inputs.push(MixInput { path: wav, start_sec: 0.0, volume: 1.0, is_music: true });
    }
    let audio_path = if mix_inputs.len() == 1 && mix_inputs[0].start_sec == 0.0 && (mix_inputs[0].volume - 1.0).abs() < 1e-3 {
        Some(mix_inputs[0].path.clone())
    } else {
        let mixed = proj_dir.join("audio/final_mix.wav");
        ffmpeg.mix_audio(&mix_inputs, total_duration_sec as f64, &mixed).await?;
        Some(mixed)
    };

    // Subtitles if specified
    let srt_path = if !scene.subtitles.is_empty() {
        let p = proj_dir.join("exports/subtitles.srt");
        write_srt_file(&p, &scene.subtitles).await?;
        Some(p)
    } else {
        None
    };

    let ext = if format.eq_ignore_ascii_case("mov") {
        "mov"
    } else {
        "mp4"
    };
    let out_rel = format!("projects/{project_id}/exports/final_production.{ext}");
    let out_abs = storage.resolve_safe(&out_rel)?;

    ffmpeg
        .assemble_frames(
            &ordered_frames,
            fps,
            audio_path.as_deref(),
            srt_path.as_deref(),
            &out_abs,
            &scene.render_settings.video_codec,
        )
        .await?;

    let probe = ffmpeg.probe(&out_abs).await?;
    let video_sha = sha256_file(&out_abs).await?;
    let video_size = tokio::fs::metadata(&out_abs)
        .await
        .map_err(|e| SceneForgeError::Storage(e.to_string()))?
        .len();

    let video_artifact = ArtifactRecord {
        id: format!("art_{}", uuid::Uuid::new_v4().simple()),
        project_id: project_id.to_string(),
        job_id: None,
        shot_id: None,
        kind: "final_video".into(),
        filename: format!("final_production.{ext}"),
        content_type: if ext == "mov" {
            "video/quicktime".into()
        } else {
            "video/mp4".into()
        },
        sha256: video_sha,
        storage_path: out_rel,
        size_bytes: video_size,
        metadata: serde_json::to_value(&probe).unwrap_or_default(),
        created_at: Utc::now(),
    };
    db.insert_artifact(&video_artifact).await?;

    // Persist SceneIR deliverable
    let ir_rel = format!("projects/{project_id}/exports/scene_ir.json");
    let ir_abs = storage.resolve_safe(&ir_rel)?;
    let ir_bytes = serde_json::to_vec_pretty(scene)
        .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
    storage.write_atomic(&ir_abs, &ir_bytes).await?;
    let ir_sha = sceneforge_storage::sha256_bytes(&ir_bytes);
    let scene_ir_artifact = ArtifactRecord {
        id: format!("art_{}", uuid::Uuid::new_v4().simple()),
        project_id: project_id.to_string(),
        job_id: None,
        shot_id: None,
        kind: "scene_ir".into(),
        filename: "scene_ir.json".into(),
        content_type: "application/json".into(),
        sha256: ir_sha,
        storage_path: ir_rel,
        size_bytes: ir_bytes.len() as u64,
        metadata: serde_json::json!({}),
        created_at: Utc::now(),
    };
    db.insert_artifact(&scene_ir_artifact).await?;

    // Persist production manifest
    let events = db.list_events(Some(project_id), 200).await?;
    let manifest_json = serde_json::json!({
        "project_id": project_id,
        "title": scene.project.title,
        "generated_at": Utc::now(),
        "frame_count": ordered_frames.len(),
        "fps": fps,
        "duration_sec": probe.duration_sec,
        "video_artifact_id": video_artifact.id,
        "video_path": video_artifact.storage_path,
        "blend_projects": blend_paths,
        "scene_ir_path": scene_ir_artifact.storage_path,
        "audit_events_count": events.len(),
        "provenance": scene.provenance,
    });
    let man_rel = format!("projects/{project_id}/exports/production_manifest.json");
    let man_abs = storage.resolve_safe(&man_rel)?;
    let man_bytes = serde_json::to_vec_pretty(&manifest_json)
        .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
    storage.write_atomic(&man_abs, &man_bytes).await?;
    let manifest_artifact = ArtifactRecord {
        id: format!("art_{}", uuid::Uuid::new_v4().simple()),
        project_id: project_id.to_string(),
        job_id: None,
        shot_id: None,
        kind: "production_manifest".into(),
        filename: "production_manifest.json".into(),
        content_type: "application/json".into(),
        sha256: sceneforge_storage::sha256_bytes(&man_bytes),
        storage_path: man_rel,
        size_bytes: man_bytes.len() as u64,
        metadata: serde_json::json!({}),
        created_at: Utc::now(),
    };
    db.insert_artifact(&manifest_artifact).await?;

    db.update_project_stage(
        project_id,
        sceneforge_core::project::ProductionStage::Delivered,
        "completed",
    )
    .await?;

    Ok(ExportResult {
        project_id: project_id.to_string(),
        video_artifact,
        scene_ir_artifact,
        manifest_artifact,
        frame_count: ordered_frames.len(),
        probe,
    })
}
