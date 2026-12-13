//! Measured visual QA on rendered frames (PRD Section 18).
//!
//! Decodes stored PNG frames (8 or 16 bit) and computes per-frame luminance
//! statistics plus temporal deltas. Turns them, together with the geometric
//! scene report written by the Blender adapter, into actionable findings
//! with suggested SceneIR corrections.

use std::path::{Path, PathBuf};

use sceneforge_core::project::QaFinding;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FrameStats {
    pub path: String,
    pub mean_luma: f64,
    pub std_luma: f64,
    pub clipped_pct: f64,
    pub crushed_pct: f64,
    pub saturation: f64,
}

/// Decode one PNG and compute luminance statistics on a sparse pixel grid.
pub fn frame_stats(path: &Path) -> Option<FrameStats> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => 3,
    };
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let step = ((w * h) as f64 / 40_000.0).sqrt().max(1.0) as usize;
    let (mut n, mut sum, mut sum2, mut clipped, mut crushed, mut sat) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for y in (0..h).step_by(step) {
        let row = &buf[y * info.line_size..(y + 1) * info.line_size];
        for x in (0..w).step_by(step) {
            let px = &row[x * channels..x * channels + channels.min(3)];
            let (r, g, b) = if channels >= 3 {
                (px[0] as f64, px[1] as f64, px[2] as f64)
            } else {
                (px[0] as f64, px[0] as f64, px[0] as f64)
            };
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum += l;
            sum2 += l * l;
            if r >= 250.0 && g >= 250.0 && b >= 250.0 {
                clipped += 1.0;
            }
            if l <= 4.0 {
                crushed += 1.0;
            }
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            if mx > 0.0 {
                sat += (mx - mn) / mx;
            }
            n += 1.0;
        }
    }
    let mean = sum / n;
    Some(FrameStats {
        path: path.display().to_string(),
        mean_luma: mean,
        std_luma: (sum2 / n - mean * mean).max(0.0).sqrt(),
        clipped_pct: clipped / n * 100.0,
        crushed_pct: crushed / n * 100.0,
        saturation: sat / n,
    })
}

fn finding(shot: &str, issue: &str, sev: &str, details: String, op: Option<serde_json::Value>, frames: Vec<String>) -> QaFinding {
    QaFinding {
        shot_id: shot.to_string(),
        issue: issue.to_string(),
        severity: sev.to_string(),
        details,
        suggested_operation: op,
        inspected_frames: frames,
    }
}

/// Analyse up to `max_samples` evenly spaced frames of one shot.
pub fn analyse_shot_frames(shot_id: &str, frames: &[PathBuf], max_samples: usize) -> Vec<QaFinding> {
    let mut out = Vec::new();
    if frames.is_empty() {
        return out;
    }
    let stride = (frames.len() as f64 / max_samples.max(1) as f64).ceil().max(1.0) as usize;
    let sampled: Vec<&PathBuf> = frames.iter().step_by(stride).collect();
    let stats: Vec<FrameStats> = sampled.iter().filter_map(|p| frame_stats(p)).collect();
    if stats.is_empty() {
        out.push(finding(shot_id, "frames_undecodable", "high",
            "No stored frame could be decoded as PNG".into(),
            Some(serde_json::json!({"type": "rerender_shot", "shot_id": shot_id})), vec![]));
        return out;
    }

    let paths = |pred: &dyn Fn(&FrameStats) -> bool| -> Vec<String> {
        stats.iter().filter(|s| pred(s)).map(|s| s.path.clone()).collect()
    };

    let black = paths(&|s| s.mean_luma < 6.0);
    if !black.is_empty() {
        out.push(finding(shot_id, "black_frames", "high",
            format!("{} sampled frame(s) are essentially black (mean luma < 6/255)", black.len()),
            Some(serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"lighting": {"key_energy_multiplier": 2.5}, "camera": {"check_target": true}}})),
            black));
    }
    let dark = paths(&|s| (6.0..35.0).contains(&s.mean_luma) || s.crushed_pct > 45.0);
    if !dark.is_empty() {
        out.push(finding(shot_id, "underexposed", "medium",
            format!("{} sampled frame(s) underexposed (low mean luminance or >45% crushed blacks)", dark.len()),
            Some(serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"lighting": {"key_energy_multiplier": 1.6, "add_fill": true}}})),
            dark));
    }
    let blown = paths(&|s| s.clipped_pct > 12.0 || s.mean_luma > 235.0);
    if !blown.is_empty() {
        out.push(finding(shot_id, "overexposed", "medium",
            format!("{} sampled frame(s) have >12% clipped highlights", blown.len()),
            Some(serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"lighting": {"key_energy_multiplier": 0.6}, "hdri": {"strength_multiplier": 0.7}}})),
            blown));
    }
    let flat = paths(&|s| s.std_luma < 8.0 && s.mean_luma >= 6.0);
    if !flat.is_empty() {
        out.push(finding(shot_id, "flat_low_contrast", "low",
            format!("{} sampled frame(s) have almost no tonal contrast (σ < 8)", flat.len()),
            Some(serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"lighting": {"preset": "cinematic_key_fill_rim", "rim": true}}})),
            flat));
    }

    // temporal: abrupt global luminance jumps between neighbouring samples
    let mut flicker = Vec::new();
    for w in stats.windows(2) {
        let d = (w[1].mean_luma - w[0].mean_luma).abs();
        let rel = d / w[0].mean_luma.max(10.0);
        if d > 25.0 && rel > 0.35 && stride <= 3 {
            flicker.push(w[1].path.clone());
        }
    }
    if !flicker.is_empty() {
        out.push(finding(shot_id, "luminance_flicker", "medium",
            format!("{} abrupt exposure jump(s) between neighbouring frames (noise, denoiser or light flicker); intentional for lightning/explosions", flicker.len()),
            Some(serde_json::json!({"type": "rerender_shot", "shot_id": shot_id, "render_profile": "standard"})),
            flicker));
    }

    if out.is_empty() {
        let mean = stats.iter().map(|s| s.mean_luma).sum::<f64>() / stats.len() as f64;
        let contrast = stats.iter().map(|s| s.std_luma).sum::<f64>() / stats.len() as f64;
        out.push(finding(shot_id, "exposure_ok", "info",
            format!("{} frames measured: mean luma {:.0}/255, contrast σ {:.0}; no exposure, black-frame or flicker defects", stats.len(), mean, contrast),
            None, stats.iter().map(|s| s.path.clone()).collect()));
    }
    out
}

/// Convert the Blender geometric report into findings with corrective ops.
pub fn findings_from_scene_report(shot_id: &str, report: &serde_json::Value) -> Vec<QaFinding> {
    let mut out = Vec::new();
    let Some(items) = report.get("findings").and_then(|f| f.as_array()) else {
        return out;
    };
    for f in items {
        let code = f.get("code").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
        let cid = f.get("character_id").and_then(|v| v.as_str()).unwrap_or("");
        let msg = f.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let frames = f.get("frames").cloned().unwrap_or(serde_json::json!([]));
        let (sev, op) = match code {
            "OUT_OF_FRAME" => ("high", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"camera": {"target_character": cid, "framing": "medium"}}})),
            "PARTIALLY_OUT_OF_FRAME" => ("low", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"camera": {"shot_type": "wide", "target_character": cid}}})),
            "SUBJECT_TOO_SMALL" => ("low", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"camera": {"shot_type": "medium", "target_character": cid}}})),
            "SUBJECT_OCCLUDED" => ("medium", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"camera": {"orbit_deg": 25.0, "target_character": cid},
                          "environment": {"scatter_clear_radius_add": 1.5}}})),
            "CHARACTER_BELOW_GROUND" => ("medium", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"characters": {cid: {"position_z_add": f.get("value").cloned().unwrap_or(serde_json::json!(0.2))}}}})),
            "CAMERA_INSIDE_GEOMETRY" | "NO_CAMERA" => ("high", serde_json::json!({"type": "revise_shot", "shot_id": shot_id,
                "patch": {"camera": {"distance_add": 1.5}}})),
            _ => ("low", serde_json::Value::Null),
        };
        out.push(QaFinding {
            shot_id: shot_id.to_string(),
            issue: code.to_lowercase(),
            severity: sev.to_string(),
            details: format!("{msg} (frames {frames})"),
            suggested_operation: if op.is_null() { None } else { Some(op) },
            inspected_frames: vec![],
        });
    }
    out
}
