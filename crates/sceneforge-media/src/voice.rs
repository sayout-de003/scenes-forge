//! Local voice production: Piper neural TTS and Rhubarb Lip Sync.
//!
//! Both are optional native CLIs running on the server (CPU-friendly, no
//! network, no API keys). Every invocation is bounded by a semaphore and a
//! timeout, receives only validated arguments and never runs through a shell.
//!
//! * `SCENEFORGE_PIPER_BIN`    path to `piper` (default: `piper` on PATH)
//! * `SCENEFORGE_PIPER_VOICES` directory with `<voice>.onnx` + `.onnx.json`
//! * `SCENEFORGE_RHUBARB_BIN`  path to `rhubarb` (default: `rhubarb` on PATH)

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

use sceneforge_core::SceneForgeError;

const MAX_TEXT_CHARS: usize = 2_000;
const TOOL_TIMEOUT: Duration = Duration::from_secs(180);

fn limiter() -> &'static Arc<Semaphore> {
    static L: OnceLock<Arc<Semaphore>> = OnceLock::new();
    L.get_or_init(|| Arc::new(Semaphore::new(1)))
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MouthCue {
    pub start_sec: f32,
    pub end_sec: f32,
    pub shape: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceToolsStatus {
    pub piper: Option<String>,
    pub piper_voices: Vec<String>,
    pub qwen_tts_mlx: Option<String>,
    pub qwen_speakers: Vec<String>,
    pub rhubarb: Option<String>,
}

const DEFAULT_QWEN_MODEL: &str = "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-4bit";
const QWEN_SPEAKERS: &[&str] = &[
    "Ryan", "Aiden", "Vivian", "Serena", "Dylan", "Eric", "Ono_Anna", "Sohee", "Uncle_Fu",
];

fn piper_bin() -> String {
    std::env::var("SCENEFORGE_PIPER_BIN").unwrap_or_else(|_| "piper".into())
}
fn rhubarb_bin() -> String {
    std::env::var("SCENEFORGE_RHUBARB_BIN").unwrap_or_else(|_| "rhubarb".into())
}
fn voices_dir() -> PathBuf {
    PathBuf::from(std::env::var("SCENEFORGE_PIPER_VOICES").unwrap_or_else(|_| "./voices".into()))
}
fn qwen_python_bin() -> String {
    if let Ok(p) = std::env::var("SCENEFORGE_TTS_PYTHON") {
        return p;
    }
    let venv = PathBuf::from(".venv_tts/bin/python");
    if venv.exists() {
        return venv.display().to_string();
    }
    "python3".into()
}
fn qwen_model_id() -> String {
    std::env::var("SCENEFORGE_QWEN_TTS_MODEL").unwrap_or_else(|_| DEFAULT_QWEN_MODEL.into())
}

async fn qwen_mlx_works(py: &str) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            Command::new(py)
                .args(["-c", "import mlx_audio"])
                .kill_on_drop(true)
                .output()
        )
        .await,
        Ok(Ok(out)) if out.status.success()
    )
}

async fn bin_works(bin: &str, arg: &str) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), Command::new(bin).arg(arg).kill_on_drop(true).output()).await,
        Ok(Ok(_))
    )
}

pub fn list_voices() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(voices_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.strip_suffix(".onnx").map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub async fn voice_tools_status() -> VoiceToolsStatus {
    let piper = piper_bin();
    let rhubarb = rhubarb_bin();
    let qwen_py = qwen_python_bin();
    let qwen_ok = qwen_mlx_works(&qwen_py).await;
    VoiceToolsStatus {
        piper: bin_works(&piper, "--help").await.then_some(piper),
        piper_voices: list_voices(),
        qwen_tts_mlx: qwen_ok.then_some(format!("{} ({})", qwen_py, qwen_model_id())),
        qwen_speakers: if qwen_ok {
            QWEN_SPEAKERS.iter().map(|s| (*s).to_string()).collect()
        } else {
            vec![]
        },
        rhubarb: bin_works(&rhubarb, "--version").await.then_some(rhubarb),
    }
}

pub fn resolve_qwen_speaker(requested: Option<&str>, character_id: &str) -> String {
    if let Some(r) = requested {
        if valid_voice_name(r) && QWEN_SPEAKERS.iter().any(|s| s.eq_ignore_ascii_case(r)) {
            return r.to_string();
        }
    }
    let h = character_id
        .bytes()
        .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
    QWEN_SPEAKERS[(h % QWEN_SPEAKERS.len() as u64) as usize].to_string()
}

fn valid_voice_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 96
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !name.contains("..")
}

/// Pick a voice: the requested one if installed, else a stable choice per character.
pub fn resolve_voice(requested: Option<&str>, character_id: &str) -> Option<String> {
    let voices = list_voices();
    if let Some(r) = requested {
        if valid_voice_name(r) && voices.iter().any(|v| v == r) {
            return Some(r.to_string());
        }
    }
    if voices.is_empty() {
        return None;
    }
    let h = character_id.bytes().fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
    Some(voices[(h % voices.len() as u64) as usize].clone())
}

async fn run_bounded(mut cmd: Command, stdin: Option<String>, what: &str) -> Result<Vec<u8>, SceneForgeError> {
    let _permit = limiter()
        .acquire()
        .await
        .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
    cmd.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .stdin(if stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| SceneForgeError::Media(format!("{what} is not installed or failed to start: {e}")))?;
    if let (Some(text), Some(mut si)) = (stdin, child.stdin.take()) {
        si.write_all(text.as_bytes())
            .await
            .map_err(|e| SceneForgeError::Media(format!("{what} stdin: {e}")))?;
        drop(si);
    }
    let out = tokio::time::timeout(TOOL_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| SceneForgeError::Media(format!("{what} timed out after {}s", TOOL_TIMEOUT.as_secs())))?
        .map_err(|e| SceneForgeError::Media(format!("{what}: {e}")))?;
    if !out.status.success() {
        return Err(SceneForgeError::Media(format!(
            "{what} failed ({:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).chars().take(800).collect::<String>()
        )));
    }
    Ok(out.stdout)
}

/// Synthesize `text` with Piper into `out_wav`. Returns duration in seconds.
pub async fn synthesize_speech(text: &str, voice: &str, out_wav: &Path) -> Result<f32, SceneForgeError> {
    let text: String = text.chars().filter(|c| !c.is_control() || *c == '\n').collect();
    if text.trim().is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(SceneForgeError::Validation(format!(
            "dialogue text must be 1..={MAX_TEXT_CHARS} characters"
        )));
    }
    if !valid_voice_name(voice) {
        return Err(SceneForgeError::Validation(format!("invalid voice name '{voice}'")));
    }
    let model = voices_dir().join(format!("{voice}.onnx"));
    if !model.exists() {
        return Err(SceneForgeError::Media(format!(
            "Piper voice '{voice}' not found in {}",
            voices_dir().display()
        )));
    }
    if let Some(parent) = out_wav.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
    }
    let mut cmd = Command::new(piper_bin());
    cmd.arg("--model").arg(&model).arg("--output_file").arg(out_wav);
    run_bounded(cmd, Some(text), "piper").await?;
    wav_duration_sec(out_wav).await
}

/// Synthesize expressive speech using Qwen3-TTS 0.6B (4-bit via `mlx-audio`) on Apple Silicon,
/// normalizing output to 16-bit PCM WAV via FFmpeg for Rhubarb/amplitude lip-sync & mixing.
pub async fn synthesize_speech_qwen(
    text: &str,
    speaker: &str,
    emotion: Option<&str>,
    out_wav: &Path,
) -> Result<f32, SceneForgeError> {
    let text: String = text.chars().filter(|c| !c.is_control() || *c == '\n').collect();
    if text.trim().is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(SceneForgeError::Validation(format!(
            "dialogue text must be 1..={MAX_TEXT_CHARS} characters"
        )));
    }
    if !valid_voice_name(speaker) {
        return Err(SceneForgeError::Validation(format!("invalid speaker name '{speaker}'")));
    }
    if let Some(parent) = out_wav.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
    }

    let tmp_dir = out_wav.with_extension(format!("qwen_tmp_{}", uuid::Uuid::new_v4().simple()));
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(|e| SceneForgeError::Storage(e.to_string()))?;

    let py = qwen_python_bin();
    let model = qwen_model_id();
    let lang = std::env::var("SCENEFORGE_QWEN_LANG").unwrap_or_else(|_| "English".into());
    let max_tokens = (text.split_whitespace().count() * 18).clamp(80, 400);
    let mut cmd = Command::new(&py);
    cmd.args([
        "-m",
        "mlx_audio.tts.generate",
        "--model",
        &model,
        "--text",
        &text,
        "--voice",
        speaker,
        "--lang_code",
        &lang,
        "--max_tokens",
        &max_tokens.to_string(),
        "--output_path",
        &tmp_dir.display().to_string(),
        "--file_prefix",
        "line",
        "--audio_format",
        "wav",
        "--join_audio",
    ]);
    if let Some(inst) = emotion.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg("--instruct").arg(inst);
    }

    let run_res = {
        let _permit = limiter()
            .acquire()
            .await
            .map_err(|e| SceneForgeError::Internal(e.to_string()))?;
        cmd.env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", std::env::var("HOME").unwrap_or_default())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let child = cmd
            .spawn()
            .map_err(|e| SceneForgeError::Media(format!("mlx_audio failed to start: {e}")))?;
        tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
            .await
            .map_err(|_| SceneForgeError::Media("mlx_audio timed out after 300s".into()))?
            .map_err(|e| SceneForgeError::Media(format!("mlx_audio wait: {e}")))?
    };

    if !run_res.status.success() {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(SceneForgeError::Media(format!(
            "mlx_audio failed ({:?}): {}",
            run_res.status.code(),
            String::from_utf8_lossy(&run_res.stderr).chars().take(800).collect::<String>()
        )));
    }

    // Locate generated WAV (line.wav or line_000.wav)
    let mut found_wav = None;
    if let Ok(mut rd) = tokio::fs::read_dir(&tmp_dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("wav") {
                found_wav = Some(p);
                break;
            }
        }
    }
    let Some(raw_wav) = found_wav else {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(SceneForgeError::Media("mlx_audio produced no WAV file".into()));
    };

    // Normalize to 16-bit PCM WAV (24 kHz) for consistent wav_duration_sec / amplitude_cues / rhubarb
    let ff = Command::new("ffmpeg")
        .args(["-y", "-i"])
        .arg(&raw_wav)
        .args(["-acodec", "pcm_s16le", "-ar", "24000"])
        .arg(out_wav)
        .output()
        .await
        .map_err(|e| SceneForgeError::Media(format!("ffmpeg wav normalize: {e}")))?;
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    if !ff.status.success() {
        return Err(SceneForgeError::Media(format!(
            "ffmpeg wav normalize failed: {}",
            String::from_utf8_lossy(&ff.stderr)
        )));
    }

    wav_duration_sec(out_wav).await
}

/// Run Rhubarb on a WAV; `transcript` improves accuracy when available.
pub async fn lipsync_cues(wav: &Path, transcript: Option<&str>) -> Result<Vec<MouthCue>, SceneForgeError> {
    let mut cmd = Command::new(rhubarb_bin());
    cmd.arg("-f").arg("json").arg("--extendedShapes").arg("GHX").arg("-q");
    let dialog_path = wav.with_extension("dialog.txt");
    if let Some(t) = transcript {
        tokio::fs::write(&dialog_path, t.chars().take(MAX_TEXT_CHARS).collect::<String>())
            .await
            .map_err(|e| SceneForgeError::Storage(e.to_string()))?;
        cmd.arg("-d").arg(&dialog_path);
    }
    cmd.arg(wav);
    let res = run_bounded(cmd, None, "rhubarb").await;
    let _ = tokio::fs::remove_file(&dialog_path).await;
    let stdout = res?;

    #[derive(Deserialize)]
    struct Cue {
        start: f32,
        end: f32,
        value: String,
    }
    #[derive(Deserialize)]
    struct Out {
        #[serde(rename = "mouthCues")]
        mouth_cues: Vec<Cue>,
    }
    let parsed: Out = serde_json::from_slice(&stdout)
        .map_err(|e| SceneForgeError::Media(format!("rhubarb output parse: {e}")))?;
    Ok(parsed
        .mouth_cues
        .into_iter()
        .filter(|c| c.end > c.start && matches!(c.value.as_str(), "A" | "B" | "C" | "D" | "E" | "F" | "G" | "H" | "X"))
        .map(|c| MouthCue { start_sec: c.start, end_sec: c.end, shape: c.value })
        .collect())
}

/// Amplitude-driven fallback lip-sync when Rhubarb is unavailable:
/// 16-bit PCM RMS per 1/24 s window mapped to open/closed shapes.
pub async fn amplitude_cues(wav: &Path) -> Result<Vec<MouthCue>, SceneForgeError> {
    let bytes = tokio::fs::read(wav)
        .await
        .map_err(|e| SceneForgeError::Media(format!("read wav: {e}")))?;
    let (rate, channels, data) = parse_pcm16(&bytes)?;
    let win = (rate as usize / 24).max(1) * channels as usize;
    let mut cues: Vec<MouthCue> = Vec::new();
    for (i, chunk) in data.chunks(win).enumerate() {
        let rms = (chunk.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / chunk.len().max(1) as f64).sqrt() / 32768.0;
        let shape = if rms < 0.02 { "X" } else if rms < 0.06 { "B" } else if rms < 0.12 { "C" } else { "D" };
        let t0 = i as f32 / 24.0;
        let t1 = (i + 1) as f32 / 24.0;
        match cues.last_mut() {
            Some(last) if last.shape == shape => last.end_sec = t1,
            _ => cues.push(MouthCue { start_sec: t0, end_sec: t1, shape: shape.into() }),
        }
    }
    Ok(cues)
}

fn parse_pcm16(bytes: &[u8]) -> Result<(u32, u16, Vec<i16>), SceneForgeError> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(SceneForgeError::Media("not a RIFF/WAVE file".into()));
    }
    let mut pos = 12;
    let (mut rate, mut channels, mut bits) = (0u32, 0u16, 0u16);
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            channels = u16::from_le_bytes(bytes[body + 2..body + 4].try_into().unwrap());
            rate = u32::from_le_bytes(bytes[body + 4..body + 8].try_into().unwrap());
            bits = u16::from_le_bytes(bytes[body + 14..body + 16].try_into().unwrap());
        } else if id == b"data" {
            if bits != 16 || channels == 0 || rate == 0 {
                return Err(SceneForgeError::Media("only 16-bit PCM WAV is supported".into()));
            }
            let end = (body + size).min(bytes.len());
            let data = bytes[body..end]
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            return Ok((rate, channels, data));
        }
        pos = body + size + (size & 1);
    }
    Err(SceneForgeError::Media("WAV has no data chunk".into()))
}

/// Duration of a PCM WAV in seconds.
pub async fn wav_duration_sec(wav: &Path) -> Result<f32, SceneForgeError> {
    let bytes = tokio::fs::read(wav)
        .await
        .map_err(|e| SceneForgeError::Media(format!("read wav: {e}")))?;
    let (rate, channels, data) = parse_pcm16(&bytes)?;
    Ok(data.len() as f32 / channels as f32 / rate as f32)
}
