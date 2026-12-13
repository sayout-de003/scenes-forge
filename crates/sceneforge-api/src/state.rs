use std::sync::Arc;

use sceneforge_mcp::ProductionEngine;

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub api_token: Option<String>,
    pub worker_registration_secret: Option<String>,
    pub frontend_dist_dir: Option<String>,
}

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<ProductionEngine>,
    pub config: ApiConfig,
}
