use std::path::Path;
use std::time::Duration;

use reqwest::multipart;
use tracing::{error, info};

use sceneforge_core::SceneForgeError;
use sceneforge_render::ClaimedJobPayload;

use crate::blender::run_blender_adapter;

fn auth_post(
    client: &reqwest::Client,
    url: &str,
    worker_id: &str,
    worker_token: &str,
) -> reqwest::RequestBuilder {
    client
        .post(url)
        .header("X-Worker-Id", worker_id)
        .bearer_auth(worker_token)
}

async fn report_job_progress(
    client: &reqwest::Client,
    base_url: &str,
    worker_id: &str,
    worker_token: &str,
    job_id: &str,
    status: &str,
) {
    let url = format!("{base_url}/api/v1/workers/jobs/{job_id}/progress");
    let _ = auth_post(client, &url, worker_id, worker_token)
        .json(&serde_json::json!({ "status": status }))
        .send()
        .await;
}

/// Worker execution options.
#[derive(Debug, Clone)]
pub struct ExecOptions {
    pub blender_bin: String,
    pub adapter_script: std::path::PathBuf,
    pub work_root: std::path::PathBuf,
    pub asset_cache: std::path::PathBuf,
    pub timeout: Duration,
    /// Force CPU Cycles (no GPU / no Eevee display context), e.g. on a VPS.
    pub cpu_only: bool,
}

pub async fn claim_and_execute_one(
    client: &reqwest::Client,
    server_url: &str,
    worker_id: &str,
    worker_token: &str,
    opts: &ExecOptions,
) -> Result<bool, SceneForgeError> {
    let work_root = opts.work_root.as_path();
    let base_url = server_url.trim_end_matches('/');
    let claim_url = format!("{base_url}/api/v1/workers/jobs/claim");

    let resp = auth_post(client, &claim_url, worker_id, worker_token)
        .json(&serde_json::json!({ "worker_id": worker_id }))
        .send()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("claim request failed: {e}")))?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(SceneForgeError::Unauthorized(
            "worker credential rejected or expired".into(),
        ));
    }
    if !resp.status().is_success() {
        return Err(SceneForgeError::Worker(format!(
            "claim failed with status {}",
            resp.status()
        )));
    }

    let claimed: Option<ClaimedJobPayload> = resp
        .json()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("decode claim payload: {e}")))?;

    let Some(payload) = claimed else {
        return Ok(false);
    };

    let job_id = payload.job.id.clone();
    info!(job_id = %job_id, shot_id = %payload.job.shot_id, frames = payload.pending_frames.len(), "Claimed render job");

    let job_dir = work_root.join(&job_id);
    let frames_dir = job_dir.join("frames");
    tokio::fs::create_dir_all(&frames_dir)
        .await
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;

    report_job_progress(client, base_url, worker_id, worker_token, &job_id, "DOWNLOADING").await;
    let asset_paths = match crate::assets::ensure_bundles(
        client,
        base_url,
        worker_id,
        worker_token,
        &opts.asset_cache,
        &payload.assets,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            error!(job_id = %job_id, error = %err, "Asset download failed");
            let fail_url = format!("{base_url}/api/v1/workers/jobs/{job_id}/fail");
            let _ = auth_post(client, &fail_url, worker_id, worker_token)
                .json(&serde_json::json!({ "error_message": err.to_string() }))
                .send()
                .await;
            return Ok(true);
        }
    };
    let asset_index: serde_json::Map<String, serde_json::Value> = payload
        .assets
        .iter()
        .filter_map(|b| {
            asset_paths.get(&b.asset_id).map(|dir| {
                (
                    b.asset_id.clone(),
                    serde_json::json!({
                        "dir": dir.display().to_string(),
                        "entry": b.entry,
                        "roles": b.roles,
                    }),
                )
            })
        })
        .collect();

    report_job_progress(client, base_url, worker_id, worker_token, &job_id, "PREPARING").await;

    let ops_path = job_dir.join("compiled_shot.json");
    let ops_bytes = serde_json::to_vec_pretty(&payload.compiled_shot)
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
    tokio::fs::write(&ops_path, ops_bytes)
        .await
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;

    let blend_path = job_dir.join(&payload.blend_output_filename);
    let config_path = job_dir.join("render_config.json");
    let config_json = serde_json::json!({
        "frames_dir": frames_dir.display().to_string(),
        "blend_output": blend_path.display().to_string(),
        "pending_frames": payload.pending_frames,
        "assets": asset_index,
        "cpu_only": opts.cpu_only,
        "qa_report": job_dir.join("qa_scene.json").display().to_string(),
    });
    tokio::fs::write(&config_path, serde_json::to_vec_pretty(&config_json).unwrap())
        .await
        .map_err(|e| SceneForgeError::Worker(e.to_string()))?;

    report_job_progress(client, base_url, worker_id, worker_token, &job_id, "RENDERING").await;

    let exec_res = run_blender_adapter(
        &opts.blender_bin,
        &opts.adapter_script,
        &ops_path,
        &config_path,
        &job_dir,
        opts.timeout,
    )
    .await;

    if let Err(err) = exec_res {
        error!(job_id = %job_id, error = %err, "Blender execution failed");
        let fail_url = format!("{base_url}/api/v1/workers/jobs/{job_id}/fail");
        let _ = auth_post(client, &fail_url, worker_id, worker_token)
            .json(&serde_json::json!({ "error_message": err.to_string() }))
            .send()
            .await;
        // Preserve logs on failure (PRD 17.6: preserve logs).
        let _ = err;
        return Ok(true);
    }

    report_job_progress(client, base_url, worker_id, worker_token, &job_id, "UPLOADING").await;

    if let Err(err) = upload_outputs(
        client,
        base_url,
        worker_id,
        worker_token,
        &job_id,
        &payload,
        &blend_path,
        &frames_dir,
    )
    .await
    {
        error!(job_id = %job_id, error = %err, "Upload/validation failed; reporting failure for retry");
        let fail_url = format!("{base_url}/api/v1/workers/jobs/{job_id}/fail");
        let _ = auth_post(client, &fail_url, worker_id, worker_token)
            .json(&serde_json::json!({ "error_message": err.to_string() }))
            .send()
            .await;
        // Keep the job directory for diagnostics (logs, partial frames).
        return Ok(true);
    }

    let _ = tokio::fs::remove_dir_all(&job_dir).await;
    info!(job_id = %job_id, "Completed and uploaded render job");
    Ok(true)
}

/// Upload the editable .blend (streamed from disk), then validate and upload
/// every pending frame, then mark the job complete.
#[allow(clippy::too_many_arguments)]
async fn upload_outputs(
    client: &reqwest::Client,
    base_url: &str,
    worker_id: &str,
    worker_token: &str,
    job_id: &str,
    payload: &ClaimedJobPayload,
    blend_path: &Path,
    frames_dir: &Path,
) -> Result<(), SceneForgeError> {
    if blend_path.exists() {
        let file = tokio::fs::File::open(blend_path)
            .await
            .map_err(|e| SceneForgeError::Worker(e.to_string()))?;
        let len = file
            .metadata()
            .await
            .map_err(|e| SceneForgeError::Worker(e.to_string()))?
            .len();
        let stream = tokio_util::io::ReaderStream::new(file);
        let part = multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), len)
            .file_name(payload.blend_output_filename.clone());
        let form = multipart::Form::new().part("file", part);
        let up_blend = format!("{base_url}/api/v1/workers/jobs/{job_id}/upload-blend");
        let r = auth_post(client, &up_blend, worker_id, worker_token)
            .multipart(form)
            .send()
            .await
            .map_err(|e| SceneForgeError::Worker(format!("upload blend: {e}")))?;
        if !r.status().is_success() {
            let status = r.status();
            let txt = r.text().await.unwrap_or_default();
            return Err(SceneForgeError::Worker(format!(
                "upload-blend failed ({status}): {txt}"
            )));
        }
    }

    report_job_progress(client, base_url, worker_id, worker_token, job_id, "VALIDATING").await;
    for fnum in &payload.pending_frames {
        let fname = format!("frame_{fnum:05}.png");
        let fpath = frames_dir.join(&fname);
        let bytes = tokio::fs::read(&fpath).await.map_err(|e| {
            SceneForgeError::Worker(format!(
                "expected frame missing after render: {} ({e})",
                fpath.display()
            ))
        })?;
        if bytes.len() < 64 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            report_frame_failed(client, base_url, worker_id, worker_token, job_id, *fnum).await;
            return Err(SceneForgeError::Worker(format!("frame {fnum} is corrupted (invalid PNG)")));
        }
        let part = multipart::Part::bytes(bytes).file_name(fname);
        let form = multipart::Form::new()
            .text("frame_number", fnum.to_string())
            .part("file", part);
        let up_frame = format!("{base_url}/api/v1/workers/jobs/{job_id}/upload-frame");
        let r = auth_post(client, &up_frame, worker_id, worker_token)
            .multipart(form)
            .send()
            .await
            .map_err(|e| SceneForgeError::Worker(format!("upload frame {fnum}: {e}")))?;
        if !r.status().is_success() {
            let txt = r.text().await.unwrap_or_default();
            return Err(SceneForgeError::Worker(format!(
                "upload frame {fnum} rejected: {txt}"
            )));
        }
    }

    // Upload the geometric scene QA report produced inside Blender (best effort).
    if let Some(dir) = blend_path.parent() {
        let qa_path = dir.join("qa_scene.json");
        if let Ok(raw) = tokio::fs::read(&qa_path).await {
            if let Ok(report) = serde_json::from_slice::<serde_json::Value>(&raw) {
                let qa_url = format!("{base_url}/api/v1/workers/jobs/{job_id}/qa");
                match auth_post(client, &qa_url, worker_id, worker_token)
                    .json(&report)
                    .send()
                    .await
                {
                    Ok(r) if r.status().is_success() => {}
                    Ok(r) => tracing::warn!(status = %r.status(), "QA report rejected"),
                    Err(e) => tracing::warn!(error = %e, "QA report upload failed"),
                }
            }
        }
    }

    let complete_url = format!("{base_url}/api/v1/workers/jobs/{job_id}/complete");
    let comp = auth_post(client, &complete_url, worker_id, worker_token)
        .send()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("complete job: {e}")))?;
    if !comp.status().is_success() {
        let txt = comp.text().await.unwrap_or_default();
        return Err(SceneForgeError::Worker(format!("complete rejected: {txt}")));
    }
    Ok(())
}

async fn report_frame_failed(
    client: &reqwest::Client,
    base_url: &str,
    worker_id: &str,
    worker_token: &str,
    job_id: &str,
    frame_number: u32,
) {
    let url = format!("{base_url}/api/v1/workers/jobs/{job_id}/progress");
    let _ = auth_post(client, &url, worker_id, worker_token)
        .json(&serde_json::json!({
            "status": "VALIDATING",
            "frame_number": frame_number,
            "frame_status": "FAILED",
            "error_message": "corrupted frame output"
        }))
        .send()
        .await;
}
