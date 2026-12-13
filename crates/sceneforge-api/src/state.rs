use std::sync::Arc;

use sceneforge_mcp::ProductionEngine;

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub api_token: Option<String>,
    pub worker_registration_secret: Option<String>,
    pub frontend_dist_dir: Option<String>,
    /// Extra hostnames / `host:port` allowed to reach the MCP endpoint
    /// (DNS-rebinding protection). Loopback is always allowed.
    pub mcp_allowed_hosts: Vec<String>,
}

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<ProductionEngine>,
    pub config: ApiConfig,
}
