use std::path::PathBuf;

use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use sceneforge_core::{scene_ir::SceneIR, timeline::resolve_timeline, SceneForgeError};
use sceneforge_storage::{artifacts::ArtifactRecord, sha256_file, Database, StorageLayout};

use crate::{
    audio::synthesize_ambient_wav,
    ffmpeg::{FfmpegRunner, MediaProbeResult},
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
            ordered_frames.push(storage.resolve_safe(&rel)?);
        }
    }

    let proj_dir = storage.project_dir(project_id)?;
    let fps = scene.project.fps.max(1);
    let total_duration_sec = ordered_frames.len() as f32 / fps as f32;

    // Resolve or synthesize audio track
    let audio_path = if let Some(track) = scene.audio.first() {
        if let Some(ref src) = track.source_path {
            let p = PathBuf::from(src);
            if tokio::fs::try_exists(&p).await.unwrap_or(false) {
                Some(p)
            } else {
                let p_rel = storage.resolve_safe(src).ok();
                p_rel.filter(|pp| pp.exists())
            }
        } else {
            let wav = proj_dir.join("audio/score.wav");
            let mood = track.procedural_mood.as_deref().unwrap_or(&scene.project.style);
            synthesize_ambient_wav(&wav, total_duration_sec, mood).await?;
            Some(wav)
        }
    } else {
        let wav = proj_dir.join("audio/ambient_score.wav");
        synthesize_ambient_wav(&wav, total_duration_sec, &scene.project.style).await?;
        Some(wav)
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
