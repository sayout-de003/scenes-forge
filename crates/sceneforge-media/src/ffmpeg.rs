use std::path::Path;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Semaphore;

use sceneforge_core::SceneForgeError;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MediaProbeResult {
    pub duration_sec: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub has_video: bool,
    pub has_audio: bool,
}

/// Bounded FFmpeg runner (limits concurrent heavy encodes to protect 8 GB VPS RAM per PRD 23.1).
#[derive(Clone)]
pub struct FfmpegRunner {
    ffmpeg_bin: String,
    ffprobe_bin: String,
    limiter: Arc<Semaphore>,
}

impl Default for FfmpegRunner {
    fn default() -> Self {
        Self::new("ffmpeg", "ffprobe", 1)
    }
}

impl FfmpegRunner {
    pub fn new(
        ffmpeg_bin: impl Into<String>,
        ffprobe_bin: impl Into<String>,
        max_concurrent: usize,
    ) -> Self {
        Self {
            ffmpeg_bin: ffmpeg_bin.into(),
            ffprobe_bin: ffprobe_bin.into(),
            limiter: Arc::new(Semaphore::new(max_concurrent.max(1))),
        }
    }

    /// Probe a media file using the configured `ffprobe_bin`.
    pub async fn probe(&self, path: &Path) -> Result<MediaProbeResult, SceneForgeError> {
        probe_media(&self.ffprobe_bin, path).await
    }

    /// Assemble ordered frame paths (via an FFmpeg concat demuxer list) + optional audio + optional SRT into MP4/MOV.
    pub async fn assemble_frames(
        &self,
        ordered_frames: &[std::path::PathBuf],
        fps: u32,
        audio_wav: Option<&Path>,
        srt_path: Option<&Path>,
        output_path: &Path,
        video_codec: &str,
    ) -> Result<(), SceneForgeError> {
        if ordered_frames.is_empty() {
            return Err(SceneForgeError::Media(
                "cannot assemble video with zero frames".into(),
            ));
        }
        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|e| SceneForgeError::Internal(format!("ffmpeg semaphore: {e}")))?;

        if let Some(parent) = output_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SceneForgeError::Media(e.to_string()))?;
        }

        // Write concat demuxer manifest in a temp file next to output_path
        let concat_path = output_path.with_extension("concat.txt");
        let frame_dur = 1.0 / (fps.max(1) as f64);
        let mut manifest = String::new();
        for frame in ordered_frames {
            let abs = std::fs::canonicalize(frame).unwrap_or_else(|_| frame.clone());
            let escaped = abs.display().to_string().replace('\'', "'\\''");
            manifest.push_str(&format!("file '{escaped}'\nduration {frame_dur:.6}\n"));
        }
        // FFmpeg concat demuxer requires repeating the last file without duration for exact final frame display.
        if let Some(last) = ordered_frames.last() {
            let abs = std::fs::canonicalize(last).unwrap_or_else(|_| last.clone());
            let escaped = abs.display().to_string().replace('\'', "'\\''");
            manifest.push_str(&format!("file '{escaped}'\n"));
        }
        tokio::fs::write(&concat_path, manifest)
            .await
            .map_err(|e| SceneForgeError::Media(format!("write concat manifest: {e}")))?;

        let mut cmd = Command::new(&self.ffmpeg_bin);
        cmd.arg("-y")
            .arg("-f")
            .arg("concat")
            .arg("-safe")
            .arg("0")
            .arg("-i")
            .arg(&concat_path);

        if let Some(wav) = audio_wav {
            cmd.arg("-i").arg(wav);
        }
        if let Some(srt) = srt_path {
            cmd.arg("-i").arg(srt);
        }

        let codec = match video_codec {
            "libx265" | "h265" => "libx265",
            "prores" => "prores_ks",
            _ => "libx264",
        };

        cmd.arg("-c:v")
            .arg(codec)
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-r")
            .arg(fps.max(1).to_string());

        if codec == "libx264" || codec == "libx265" {
            cmd.arg("-preset").arg("medium").arg("-crf").arg("18");
        }

        if audio_wav.is_some() {
            cmd.arg("-c:a").arg("aac").arg("-b:a").arg("192k").arg("-shortest");
        }
        if srt_path.is_some() {
            cmd.arg("-c:s").arg("mov_text");
        }

        cmd.arg("-movflags").arg("+faststart").arg(output_path);

        let out = cmd
            .output()
            .await
            .map_err(|e| SceneForgeError::Media(format!("spawn ffmpeg: {e}")))?;
        let _ = tokio::fs::remove_file(&concat_path).await;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(SceneForgeError::Media(format!(
                "ffmpeg failed ({:?}): {stderr}",
                out.status.code()
            )));
        }

        Ok(())
    }
}

pub async fn check_ffmpeg_available(ffmpeg_bin: &str) -> Result<String, SceneForgeError> {
    let out = Command::new(ffmpeg_bin)
        .arg("-version")
        .output()
        .await
        .map_err(|e| SceneForgeError::Media(format!("ffmpeg unavailable: {e}")))?;
    if !out.status.success() {
        return Err(SceneForgeError::Media("ffmpeg -version failed".into()));
    }
    let first_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("ffmpeg")
        .to_string();
    Ok(first_line)
}

pub async fn probe_media(ffprobe_bin: &str, path: &Path) -> Result<MediaProbeResult, SceneForgeError> {
    let out = Command::new(ffprobe_bin)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .await
        .map_err(|e| SceneForgeError::Media(format!("spawn ffprobe: {e}")))?;
    if !out.status.success() {
        return Err(SceneForgeError::Media("ffprobe failed".into()));
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| SceneForgeError::Media(format!("parse ffprobe json: {e}")))?;

    let duration_sec = val["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let streams = val["streams"].as_array().cloned().unwrap_or_default();
    let mut width = None;
    let mut height = None;
    let mut has_video = false;
    let mut has_audio = false;
    for s in streams {
        match s["codec_type"].as_str() {
            Some("video") => {
                has_video = true;
                width = s["width"].as_u64().map(|v| v as u32);
                height = s["height"].as_u64().map(|v| v as u32);
            }
            Some("audio") => {
                has_audio = true;
            }
            _ => {}
        }
    }

    Ok(MediaProbeResult {
        duration_sec,
        width,
        height,
        has_video,
        has_audio,
    })
}

/// One input of a multi-track mix.
#[derive(Debug, Clone)]
pub struct MixInput {
    pub path: std::path::PathBuf,
    pub start_sec: f64,
    pub volume: f32,
    /// Duck this (music) track under dialogue.
    pub is_music: bool,
}

impl FfmpegRunner {
    /// Mix music + dialogue + SFX into one 48 kHz stereo WAV with offsets,
    /// per-track gain, sidechain ducking of music under dialogue and a
    /// loudness-normalised master (EBU R128, -16 LUFS).
    pub async fn mix_audio(
        &self,
        inputs: &[MixInput],
        duration_sec: f64,
        out_wav: &Path,
    ) -> Result<(), SceneForgeError> {
        if inputs.is_empty() {
            return Err(SceneForgeError::Media("mix_audio: no inputs".into()));
        }
        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        let mut cmd = Command::new(&self.ffmpeg_bin);
        cmd.arg("-y");
        for i in inputs {
            cmd.arg("-i").arg(&i.path);
        }
        let mut filters = Vec::new();
        let mut music = Vec::new();
        let mut voices = Vec::new();
        for (idx, i) in inputs.iter().enumerate() {
            let delay_ms = (i.start_sec.max(0.0) * 1000.0).round() as u64;
            let label = format!("t{idx}");
            filters.push(format!(
                "[{idx}:a]aresample=48000,aformat=channel_layouts=stereo,adelay={delay_ms}|{delay_ms},volume={:.3}[{label}]",
                i.volume.clamp(0.0, 4.0)
            ));
            if i.is_music { music.push(label) } else { voices.push(label) }
        }
        let mix_label = |labels: &[String], out: &str, filters: &mut Vec<String>| {
            if labels.len() == 1 {
                filters.push(format!("[{}]anull[{out}]", labels[0]));
            } else {
                let ins: String = labels.iter().map(|l| format!("[{l}]")).collect();
                filters.push(format!("{ins}amix=inputs={}:duration=longest:normalize=0[{out}]", labels.len()));
            }
        };
        let final_label = match (music.is_empty(), voices.is_empty()) {
            (false, false) => {
                mix_label(&music, "mus", &mut filters);
                mix_label(&voices, "vox", &mut filters);
                filters.push("[vox]asplit=2[vox1][vox2]".into());
                filters.push("[mus][vox1]sidechaincompress=threshold=0.04:ratio=6:attack=20:release=400[duck]".into());
                filters.push("[duck][vox2]amix=inputs=2:duration=longest:normalize=0[pre]".into());
                "pre"
            }
            (false, true) => { mix_label(&music, "pre", &mut filters); "pre" }
            _ => { mix_label(&voices, "pre", &mut filters); "pre" }
        };
        filters.push(format!(
            "[{final_label}]apad,atrim=0:{duration_sec:.3},loudnorm=I=-16:TP=-1.5:LRA=11[out]"
        ));
        cmd.arg("-filter_complex")
            .arg(filters.join(";"))
            .arg("-map")
            .arg("[out]")
            .arg("-ar")
            .arg("48000")
            .arg("-c:a")
            .arg("pcm_s16le")
            .arg(out_wav)
            .kill_on_drop(true);
        let out = tokio::time::timeout(std::time::Duration::from_secs(600), cmd.output())
            .await
            .map_err(|_| SceneForgeError::Media("ffmpeg audio mix timed out".into()))?
            .map_err(|e| SceneForgeError::Media(format!("spawn ffmpeg: {e}")))?;
        if !out.status.success() {
            return Err(SceneForgeError::Media(format!(
                "ffmpeg audio mix failed: {}",
                String::from_utf8_lossy(&out.stderr).chars().rev().take(1200).collect::<String>().chars().rev().collect::<String>()
            )));
        }
        Ok(())
    }
}

