use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tracing::warn;

use crate::registration::collect_disk_free_bytes;

pub fn spawn_heartbeat_loop(
    client: reqwest::Client,
    server_url: String,
    worker_id: String,
    worker_token: Arc<RwLock<String>>,
    active_workload: Arc<AtomicU32>,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        let url = format!("{}/api/v1/workers/heartbeat", server_url.trim_end_matches('/'));
        loop {
            ticker.tick().await;
            let body = serde_json::json!({
                "worker_id": worker_id,
                "current_workload": active_workload.load(Ordering::Relaxed),
                "disk_free_bytes": collect_disk_free_bytes(),
                "status": "online"
            });
            let token = worker_token.read().map(|t| t.clone()).unwrap_or_default();
            let res = client
                .post(&url)
                .header("X-Worker-Id", &worker_id)
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await;
            match res {
                Err(e) => warn!(error = %e, "Worker heartbeat failed"),
                Ok(r) if !r.status().is_success() => {
                    warn!(status = %r.status(), "Worker heartbeat rejected (credential may have expired)")
                }
                Ok(_) => {}
            }
        }
    })
}
