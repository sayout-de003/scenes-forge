use std::path::Path;

use sceneforge_core::{scene_ir::SubtitleCueIR, SceneForgeError};

fn fmt_srt_time(seconds: f32) -> String {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

pub fn render_srt(cues: &[SubtitleCueIR]) -> String {
    let mut out = String::new();
    for (idx, cue) in cues.iter().enumerate() {
        let num = if cue.index > 0 { cue.index } else { (idx + 1) as u32 };
        out.push_str(&format!(
            "{num}\n{} --> {}\n{}\n\n",
            fmt_srt_time(cue.start_sec),
            fmt_srt_time(cue.end_sec),
            cue.text.trim()
        ));
    }
    out
}

pub async fn write_srt_file(path: &Path, cues: &[SubtitleCueIR]) -> Result<(), SceneForgeError> {
    let content = render_srt(cues);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| SceneForgeError::Media(e.to_string()))?;
    }
    tokio::fs::write(path, content)
        .await
        .map_err(|e| SceneForgeError::Media(format!("write srt: {e}")))?;
    Ok(())
}
