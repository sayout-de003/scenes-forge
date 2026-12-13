use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use clap::Parser;
use sceneforge_core::SceneForgeError;
use sceneforge_worker::{
    executor::claim_and_execute_one, heartbeat::spawn_heartbeat_loop,
    registration::register_with_coordinator,
};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "sceneforge-worker", about = "SceneForge remote laptop/GPU rendering worker")]
struct Args {
    #[arg(long, env = "SCENEFORGE_SERVER_URL", default_value = "http://127.0.0.1:8080")]
    server_url: String,

    #[arg(long, env = "SCENEFORGE_API_TOKEN")]
    api_token: Option<String>,

    #[arg(long, env = "SCENEFORGE_WORKER_ID")]
    worker_id: Option<String>,

    #[arg(long, env = "SCENEFORGE_WORKER_NAME", default_value = "laptop-blender-worker")]
    worker_name: String,

    #[arg(long, env = "SCENEFORGE_BLENDER_BIN", default_value = "blender")]
    blender_bin: String,

    #[arg(long, env = "SCENEFORGE_ADAPTER_SCRIPT", default_value = "blender_adapter/scene_executor.py")]
    adapter_script: PathBuf,

    #[arg(long, env = "SCENEFORGE_WORK_DIR", default_value = "./worker_tmp")]
    work_dir: PathBuf,

    #[arg(long, default_value_t = 3)]
    poll_interval_secs: u64,

    #[arg(long, default_value_t = 1800)]
    job_timeout_secs: u64,

    /// Persistent cache for downloaded asset bundles.
    #[arg(long, env = "SCENEFORGE_ASSET_CACHE", default_value = "./asset_cache")]
    asset_cache: PathBuf,

    /// Render with CPU Cycles only (servers without a GPU / display).
    #[arg(long, env = "SCENEFORGE_CPU_ONLY", action = clap::ArgAction::SetTrue, value_parser = clap::builder::BoolishValueParser::new())]
    cpu_only: bool,

    /// Process at most N jobs and exit cleanly (useful for CI/local pipeline runs).
    #[arg(long)]
    max_jobs: Option<usize>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let args = Args::parse();
    tokio::fs::create_dir_all(&args.work_dir).await?;
    let adapter_script = std::fs::canonicalize(&args.adapter_script).unwrap_or(args.adapter_script);
    let work_dir = std::fs::canonicalize(&args.work_dir).unwrap_or(args.work_dir.clone());
    tokio::fs::create_dir_all(&args.asset_cache).await?;
    let asset_cache = std::fs::canonicalize(&args.asset_cache).unwrap_or(args.asset_cache.clone());
    let exec_opts = sceneforge_worker::executor::ExecOptions {
        blender_bin: args.blender_bin.clone(),
        adapter_script: adapter_script.clone(),
        work_root: work_dir.clone(),
        asset_cache,
        timeout: Duration::from_secs(args.job_timeout_secs),
        cpu_only: args.cpu_only,
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;

    let reg = register_with_coordinator(
        &client,
        &args.server_url,
        args.api_token.as_deref(),
        args.worker_id,
        &args.worker_name,
        &args.blender_bin,
    )
    .await?;

    info!(
        worker_id = %reg.worker.id,
        blender = %reg.worker.blender_version,
        engines = ?reg.worker.render_engines,
        "Registered remote render worker"
    );

    let worker_id = reg.worker.id.clone();
    let token = Arc::new(RwLock::new(reg.worker_token.clone()));
    let active_workload = Arc::new(AtomicU32::new(0));
    let _hb = spawn_heartbeat_loop(
        client.clone(),
        args.server_url.clone(),
        worker_id.clone(),
        token.clone(),
        active_workload.clone(),
        Duration::from_secs(10),
    );

    let mut processed = 0usize;
    loop {
        if let Some(limit) = args.max_jobs {
            if processed >= limit {
                info!(processed, "Reached max-jobs limit; exiting cleanly");
                break;
            }
        }

        active_workload.store(1, Ordering::Relaxed);
        let current_token = token.read().map(|t| t.clone()).unwrap_or_default();
        match claim_and_execute_one(
            &client,
            &args.server_url,
            &worker_id,
            &current_token,
            &exec_opts,
        )
        .await
        {
            Ok(true) => {
                processed += 1;
                active_workload.store(0, Ordering::Relaxed);
                continue;
            }
            Ok(false) => {
                active_workload.store(0, Ordering::Relaxed);
            }
            Err(SceneForgeError::Unauthorized(msg)) => {
                active_workload.store(0, Ordering::Relaxed);
                warn!(reason = %msg, "Worker credential expired; re-registering with coordinator");
                match register_with_coordinator(
                    &client,
                    &args.server_url,
                    args.api_token.as_deref(),
                    Some(worker_id.clone()),
                    &args.worker_name,
                    &args.blender_bin,
                )
                .await
                {
                    Ok(fresh) => {
                        if let Ok(mut t) = token.write() {
                            *t = fresh.worker_token;
                        }
                        info!("Obtained fresh short-lived worker credential");
                        continue;
                    }
                    Err(e) => error!(error = %e, "Re-registration failed"),
                }
            }
            Err(e) => {
                active_workload.store(0, Ordering::Relaxed);
                error!(error = %e, "Render job execution error");
            }
        }

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                warn!("Worker received Ctrl+C; shutting down");
                break;
            }
            _ = tokio::time::sleep(Duration::from_secs(args.poll_interval_secs)) => {}
        }
    }

    Ok(())
}
