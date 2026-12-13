use std::f32::consts::TAU;
use std::path::Path;

use sceneforge_core::SceneForgeError;

/// Generate a deterministic 16-bit stereo PCM WAV ambient score (zero external audio model needed)
/// so assembled productions have synchronized audio tracks ready for FFmpeg mixing.
pub async fn synthesize_ambient_wav(
    output_path: &Path,
    duration_sec: f32,
    mood: &str,
) -> Result<(), SceneForgeError> {
    let sample_rate: u32 = 44100;
    let channels: u16 = 2;
    let total_samples = ((duration_sec.max(1.0)) * sample_rate as f32) as usize;
    let mood_owned = mood.to_lowercase();

    let wav_bytes = tokio::task::spawn_blocking(move || {
        // Choose harmonic chord frequencies based on mood
        let freqs: [f32; 4] = if mood_owned.contains("devotional") || mood_owned.contains("flute") {
            [220.0, 277.18, 329.63, 440.0] // A major warm drone
        } else if mood_owned.contains("epic") || mood_owned.contains("mystic") {
            [146.83, 220.0, 261.63, 329.63] // D minor cinematic pad
        } else {
            [196.0, 246.94, 293.66, 392.0] // G major open pad
        };

        let data_bytes_len = (total_samples * channels as usize * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes_len as usize);

        // RIFF WAV header
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes_len).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        let byte_rate = sample_rate * channels as u32 * 2;
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&(channels * 2).to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes_len.to_le_bytes());

        let fade_samples = (sample_rate as f32 * 1.5) as usize;
        for i in 0..total_samples {
            let t = i as f32 / sample_rate as f32;
            let env_in = if i < fade_samples {
                i as f32 / fade_samples as f32
            } else {
                1.0
            };
            let env_out = if i + fade_samples > total_samples {
                (total_samples - i) as f32 / fade_samples as f32
            } else {
                1.0
            };
            let env = (env_in.min(env_out)).clamp(0.0, 1.0);
            let swell = 0.7 + 0.3 * (TAU * 0.12 * t).sin();

            let mut left = 0.0f32;
            let mut right = 0.0f32;
            for (idx, &f) in freqs.iter().enumerate() {
                let detune = 1.0 + (idx as f32 * 0.0012);
                left += (TAU * f * t).sin() * 0.14;
                right += (TAU * f * detune * t).sin() * 0.14;
            }
            // Gentle chime shimmer at midpoint
            let chime_env = (-((t - duration_sec * 0.55).abs() * 1.6)).exp();
            let chime = (TAU * 880.0 * t).sin() * chime_env * 0.08;

            let l_pcm = ((left + chime) * env * swell * i16::MAX as f32) as i16;
            let r_pcm = ((right + chime) * env * swell * i16::MAX as f32) as i16;
            buf.extend_from_slice(&l_pcm.to_le_bytes());
            buf.extend_from_slice(&r_pcm.to_le_bytes());
        }
        buf
    })
    .await
    .map_err(|e| SceneForgeError::Media(format!("audio synthesis task: {e}")))?;

    if let Some(parent) = output_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| SceneForgeError::Media(e.to_string()))?;
    }
    tokio::fs::write(output_path, wav_bytes)
        .await
        .map_err(|e| SceneForgeError::Media(format!("write wav: {e}")))?;
    Ok(())
}
