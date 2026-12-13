use std::sync::Arc;

use axum::{
    extract::DefaultBodyLimit,
    middleware,
    routing::{get, post},
    Json, Router,
};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use sceneforge_mcp::SceneForgeMcp;

use crate::{
    auth::{require_api_auth, require_worker_auth},
    events,
    routes::{assets, exports, projects, realism, renders, scenes, workers},
    state::AppState,
};

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "sceneforge-server",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub fn build_router(state: AppState) -> Router {
    let mcp_engine = state.engine.clone();
    let mcp_service = StreamableHttpService::new(
        move || Ok(SceneForgeMcp::new(mcp_engine.clone())),
        Arc::new(LocalSessionManager::default()),
        {
            let mut cfg = StreamableHttpServerConfig::default();
            for h in &state.config.mcp_allowed_hosts {
                if !h.trim().is_empty() && !cfg.allowed_hosts.contains(h) {
                    cfg.allowed_hosts.push(h.trim().to_string());
                }
            }
            cfg
        },
    );

    let api_routes = Router::new()
        // Projects & production lifecycle
        .route(
            "/projects",
            post(projects::create_project).get(projects::list_projects),
        )
        .route(
            "/projects/{id}",
            get(projects::get_project)
                .patch(projects::patch_project)
                .delete(projects::delete_project),
        )
        .route("/projects/{id}/plan", post(projects::plan_project))
        .route(
            "/projects/{id}/storyboard",
            post(projects::update_storyboard),
        )
        .route("/projects/{id}/approve", post(projects::approve_project))
        .route("/projects/{id}/continue", post(projects::continue_project))
        .route("/projects/{id}/revise", post(projects::revise_project))
        .route("/projects/{id}/status", get(projects::get_status))
        .route(
            "/projects/{id}/artifacts",
            get(projects::list_project_artifacts),
        )
        .route(
            "/projects/{id}/events-history",
            get(projects::list_project_events),
        )
        // Characters & assets
        .route(
            "/characters",
            post(assets::create_character).get(assets::list_characters),
        )
        .route(
            "/characters/{id}",
            get(assets::get_character).patch(assets::patch_character),
        )
        .route("/assets/polyhaven/search", post(realism::polyhaven_search))
        .route("/assets/polyhaven/import", post(realism::polyhaven_import))
        .route("/assets/import-url", post(realism::import_url))
        .route("/assets/import-uploaded", post(realism::import_uploaded))
        .route("/voice/status", get(realism::voice_status))
        .route(
            "/projects/{id}/characters/{character_id}/model",
            post(realism::assign_model),
        )
        .route(
            "/projects/{id}/shots/{shot_id}/dialogue",
            post(realism::add_dialogue),
        )
        .route("/projects/{id}/dialogue/prepare", post(realism::prepare_dialogue))
        .route("/projects/{id}/enhance-realism", post(realism::enhance_realism))
        .route("/projects/{id}/video-format", post(projects::set_video_format))
        .route("/projects/{id}/inspect", get(realism::inspect))
        .route("/assets/search", post(assets::search_assets))
        .route("/assets/import", post(assets::import_asset))
        .route("/assets/generate", post(assets::generate_asset))
        .route("/assets/motion-library", get(assets::list_motion_library))
        .route("/assets/{id}", get(assets::get_asset))
        // Scenes & compilation
        .route("/scenes/compile", post(scenes::compile_scene))
        .route("/scenes/validate", post(scenes::validate_scene))
        .route("/scenes/{id}", get(scenes::get_scene).patch(scenes::patch_scene))
        // Renders
        .route("/renders", post(renders::submit_render).get(renders::list_renders))
        .route("/renders/{id}", get(renders::get_render))
        .route("/renders/{id}/cancel", post(renders::cancel_render))
        .route("/renders/{id}/retry", post(renders::retry_render))
        .route("/renders/{id}/frames", get(renders::get_render_frames))
        // Workers listing & registration
        .route("/workers", get(workers::list_workers))
        .route("/workers/register", post(workers::register_worker))
        // Exports & artifact streaming
        .route("/exports", post(exports::create_export))
        .route("/exports/{id}", get(exports::get_export))
        .route("/exports/{id}/download", get(exports::download_artifact))
        .route("/artifacts/{id}/download", get(exports::download_artifact))
        // SSE live updates
        .route("/events", get(events::all_events))
        .route("/projects/{id}/events", get(events::project_events))
        .route("/renders/{id}/events", get(events::render_events))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_auth,
        ));

    // Worker authenticated endpoints (support up to 256MB .blend/frame uploads)
    let worker_routes = Router::new()
        .route("/workers/heartbeat", post(workers::heartbeat))
        .route("/workers/jobs/claim", post(workers::claim_job))
        .route("/workers/jobs/{id}/progress", post(workers::report_progress))
        .route(
            "/workers/jobs/{id}/upload-frame",
            post(workers::upload_frame),
        )
        .route(
            "/workers/jobs/{id}/upload-blend",
            post(workers::upload_blend),
        )
        .route(
            "/workers/assets/{asset_id}/files/{*file_path}",
            get(workers::download_asset_file),
        )
        .route("/workers/jobs/{id}/qa", post(workers::upload_qa_report))
        .route("/workers/jobs/{id}/complete", post(workers::complete_job))
        .route("/workers/jobs/{id}/fail", post(workers::fail_job))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_worker_auth,
        ));

    let mcp_router = Router::new()
        .nest_service("/mcp", mcp_service)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_auth,
        ));

    let mut app = Router::new()
        .route("/health", get(health))
        .nest("/api/v1", api_routes.merge(worker_routes))
        .merge(mcp_router)
        .layer(TraceLayer::new_for_http())
        .layer(CorsLayer::permissive())
        .with_state(state.clone());

    if let Some(ref dist_dir) = state.config.frontend_dist_dir {
        let index_html = format!("{dist_dir}/index.html");
        let serve = ServeDir::new(dist_dir).not_found_service(ServeFile::new(index_html));
        app = app.fallback_service(serve);
    }

    app
}
