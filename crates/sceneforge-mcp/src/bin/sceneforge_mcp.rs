use std::sync::Arc;

use clap::Parser;
use rmcp::{transport::io::stdio, ServiceExt};
use sceneforge_mcp::{ProductionEngine, SceneForgeMcp};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "sceneforge-mcp", about = "SceneForge stdio MCP server for Claude Code and Antigravity")]
struct Args {
    #[arg(long, env = "SCENEFORGE_DATABASE_URL", default_value = "sqlite://sceneforge.db")]
    database_url: String,

    #[arg(long, env = "SCENEFORGE_STORAGE_ROOT", default_value = "./storage")]
    storage_root: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Log to stderr so stdout remains clean JSON-RPC for MCP stdio transport.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let args = Args::parse();
    let engine = Arc::new(ProductionEngine::initialize(&args.database_url, &args.storage_root).await?);
    let server = SceneForgeMcp::new(engine);

    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
