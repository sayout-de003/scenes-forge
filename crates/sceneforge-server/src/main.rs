use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use sceneforge_api::{build_router, ApiConfig, AppState};
use sceneforge_mcp::ProductionEngine;
use sceneforge_render::recovery::spawn_recovery_watchdog;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "sceneforge-server", about = "SceneForge central Rust coordinator (REST + SSE + MCP Streamable HTTP)")]
struct Args {
    #[arg(long, env = "SCENEFORGE_BIND", default_value = "0.0.0.0:8080")]
    bind: String,

    #[arg(long, env = "SCENEFORGE_DATABASE_URL", default_value = "sqlite://sceneforge.db")]
    database_url: String,

    #[arg(long, env = "SCENEFORGE_STORAGE_ROOT", default_value = "./storage")]
    storage_root: String,

    #[arg(long, env = "SCENEFORGE_API_TOKEN")]
    api_token: Option<String>,

    /// Comma-separated public hostnames/IPs (optionally host:port) allowed to
    /// use the MCP endpoint, e.g. "187.55.162.114,studio.example.com".
    #[arg(long, env = "SCENEFORGE_ALLOWED_HOSTS", value_delimiter = ',')]
    allowed_hosts: Vec<String>,

    #[arg(long, env = "SCENEFORGE_FRONTEND_DIST")]
    frontend_dist: Option<String>,

    /// Write SceneIR and related JSON Schemas into DIR and exit.
    #[arg(long, value_name = "DIR")]
    export_schemas: Option<std::path::PathBuf>,
}

fn export_schemas(dir: &std::path::Path) -> anyhow::Result<()> {
    use sceneforge_core::{
        project::{ProductionStatus, QaFinding},
        CompiledScene, ValidationReport,
    };
    std::fs::create_dir_all(dir)?;
    let write = |name: &str, v: serde_json::Value| -> anyhow::Result<()> {
        let path = dir.join(name);
        std::fs::write(&path, serde_json::to_vec_pretty(&v)?)?;
        info!(path = %path.display(), "wrote schema");
        Ok(())
    };
    write("sceneir.schema.json", sceneforge_compiler::scene_ir_json_schema())?;
    write(
        "compiled_scene.schema.json",
        serde_json::to_value(schemars::schema_for!(CompiledScene))?,
    )?;
    write(
        "validation_report.schema.json",
        serde_json::to_value(schemars::schema_for!(ValidationReport))?,
    )?;
    write(
        "production_status.schema.json",
        serde_json::to_value(schemars::schema_for!(ProductionStatus))?,
    )?;
    write(
        "qa_finding.schema.json",
        serde_json::to_value(schemars::schema_for!(QaFinding))?,
    )?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let args = Args::parse();
    if let Some(dir) = &args.export_schemas {
        return export_schemas(dir);
    }
    if args.api_token.is_none() {
        warn!("SCENEFORGE_API_TOKEN is not set; running in unauthenticated local-development mode");
    }

    let engine = Arc::new(ProductionEngine::initialize(&args.database_url, &args.storage_root).await?);

    // Spawn worker heartbeat timeout & automatic job reassignment watchdog (PRD 17.6 & 23.4)
    let _watchdog = spawn_recovery_watchdog(
        engine.db.clone(),
        engine.events_tx.clone(),
        Duration::from_secs(45),
        Duration::from_secs(10),
    );

    let frontend_dist_dir = args.frontend_dist.or_else(|| {
        let candidate = std::path::Path::new("frontend/dist");
        candidate.exists().then(|| "frontend/dist".to_string())
    });

    let state = AppState {
        engine,
        config: ApiConfig {
            api_token: args.api_token,
            worker_registration_secret: None,
            frontend_dist_dir,
            mcp_allowed_hosts: args.allowed_hosts,
        },
    };

    let app = build_router(state);
    let addr: SocketAddr = args.bind.parse()?;
    info!(%addr, "SceneForge Rust server listening (REST /api/v1, SSE /api/v1/events, MCP /mcp)");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("Shutting down sceneforge-server");
        })
        .await?;

    Ok(())
}
