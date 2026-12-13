use sysinfo::{Disks, System};

use sceneforge_core::SceneForgeError;
use sceneforge_render::workers::{WorkerRegistrationRequest, WorkerRegistrationResponse};

use crate::blender::probe_blender;

pub fn collect_disk_free_bytes() -> u64 {
    let disks = Disks::new_with_refreshed_list();
    disks
        .iter()
        .map(|d| d.available_space())
        .max()
        .unwrap_or(0)
}

pub async fn register_with_coordinator(
    client: &reqwest::Client,
    server_url: &str,
    api_token: Option<&str>,
    worker_id: Option<String>,
    worker_name: &str,
    blender_bin: &str,
) -> Result<WorkerRegistrationResponse, SceneForgeError> {
    let caps = probe_blender(blender_bin).await?;

    let mut sys = System::new_all();
    sys.refresh_all();
    let cpu_info = sys
        .cpus()
        .first()
        .map(|c| format!("{} ({} cores)", c.brand(), sys.cpus().len()))
        .unwrap_or_else(|| format!("{} cores", sys.cpus().len()));
    let ram_bytes = sys.total_memory();
    let os_name = format!(
        "{} {}",
        System::name().unwrap_or_else(|| "UnknownOS".into()),
        System::os_version().unwrap_or_default()
    );

    let req_body = WorkerRegistrationRequest {
        worker_id,
        name: worker_name.to_string(),
        cpu_info,
        ram_bytes,
        gpu_info: caps.gpu_info,
        blender_version: caps.version,
        render_engines: caps.render_engines,
        disk_free_bytes: collect_disk_free_bytes(),
        os_name,
        supported_formats: vec!["PNG".into(), "EXR".into(), "BLEND".into()],
    };

    let url = format!("{}/api/v1/workers/register", server_url.trim_end_matches('/'));
    let mut builder = client.post(&url).json(&req_body);
    if let Some(tok) = api_token {
        builder = builder.bearer_auth(tok);
    }

    let resp = builder
        .send()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("register request failed: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(SceneForgeError::Worker(format!(
            "worker registration failed ({status}): {txt}"
        )));
    }

    resp.json::<WorkerRegistrationResponse>()
        .await
        .map_err(|e| SceneForgeError::Worker(format!("parse registration response: {e}")))
}
