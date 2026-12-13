use std::sync::Arc;

use sceneforge_api::{build_router, ApiConfig, AppState};
use sceneforge_mcp::ProductionEngine;

async fn spawn_test_server(api_token: Option<String>) -> (String, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("sf_api_test_{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&tmp).await.unwrap();
    let db_path = tmp.join("test.db");
    let db_url = format!("sqlite://{}", db_path.display());
    let storage_dir = tmp.join("storage");

    let engine = Arc::new(
        ProductionEngine::initialize(&db_url, storage_dir.to_str().unwrap())
            .await
            .unwrap(),
    );
    let state = AppState {
        engine,
        config: ApiConfig {
            api_token,
            worker_registration_secret: None,
            frontend_dist_dir: None,
            mcp_allowed_hosts: vec![],
        },
    };
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}"), tmp)
}

#[tokio::test]
async fn rest_api_auth_projects_workers_and_frame_retry_flow() {
    let (base, tmp) = spawn_test_server(Some("secret_token_123".into())).await;
    let client = reqwest::Client::new();

    // 1. Health is public
    let health = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health.status(), 200);

    // 2. Protected route rejects missing token
    let unauth = client
        .get(format!("{base}/api/v1/projects"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 3. Create production with valid token
    let created = client
        .post(format!("{base}/api/v1/projects"))
        .bearer_auth("secret_token_123")
        .json(&serde_json::json!({
            "title": "Test Warrior",
            "creative_prompt": "Create a stylized young warrior standing in an ancient forest. A giant mythical creature emerges.",
            "duration_seconds": 8,
            "render_profile": "draft",
            "auto_submit_render": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let body: serde_json::Value = created.json().await.unwrap();
    let project_id = body["project"]["id"].as_str().unwrap().to_string();
    let jobs = body["render_jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 4);
    let job_id = jobs[0]["id"].as_str().unwrap().to_string();

    // 4. Register worker -> receive worker token -> claim job with worker token
    let reg = client
        .post(format!("{base}/api/v1/workers/register"))
        .bearer_auth("secret_token_123")
        .json(&serde_json::json!({
            "name": "test-laptop",
            "cpu_info": "Apple M1",
            "ram_bytes": 8589934592u64,
            "gpu_info": "Apple Metal",
            "blender_version": "5.3.0",
            "render_engines": ["BLENDER_EEVEE"],
            "disk_free_bytes": 40000000000u64,
            "os_name": "macOS",
            "supported_formats": ["PNG", "BLEND"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg.status(), 200);
    let reg_json: serde_json::Value = reg.json().await.unwrap();
    let worker_id = reg_json["worker"]["id"].as_str().unwrap().to_string();
    let worker_token = reg_json["worker_token"].as_str().unwrap().to_string();

    let claim = client
        .post(format!("{base}/api/v1/workers/jobs/claim"))
        .header("X-Worker-Id", &worker_id)
        .bearer_auth(&worker_token)
        .json(&serde_json::json!({ "worker_id": worker_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);
    let claimed: serde_json::Value = claim.json().await.unwrap();
    assert_eq!(claimed["job"]["id"].as_str().unwrap(), job_id);

    // 5. Simulate partial frame failure and verify retry only resets non-completed frames
    let prog = client
        .post(format!("{base}/api/v1/workers/jobs/{job_id}/progress"))
        .header("X-Worker-Id", &worker_id)
        .bearer_auth(&worker_token)
        .json(&serde_json::json!({
            "status": "RENDERING",
            "frame_number": 1,
            "frame_status": "COMPLETED"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(prog.status(), 200);

    let fail_f2 = client
        .post(format!("{base}/api/v1/workers/jobs/{job_id}/progress"))
        .header("X-Worker-Id", &worker_id)
        .bearer_auth(&worker_token)
        .json(&serde_json::json!({
            "status": "FAILED",
            "frame_number": 2,
            "frame_status": "FAILED",
            "error_message": "gpu reset"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(fail_f2.status(), 200);

    let retry = client
        .post(format!("{base}/api/v1/renders/{job_id}/retry"))
        .bearer_auth("secret_token_123")
        .send()
        .await
        .unwrap();
    assert_eq!(retry.status(), 200);
    let retry_json: serde_json::Value = retry.json().await.unwrap();
    let retried_frames = retry_json["retried_frames"].as_array().unwrap();
    // Frame 1 stayed COMPLETED; remaining frames reset for retry
    assert!(!retried_frames.iter().any(|v| v.as_u64() == Some(1)));
    assert!(retried_frames.iter().any(|v| v.as_u64() == Some(2)));

    // Verify status endpoint
    let status = client
        .get(format!("{base}/api/v1/projects/{project_id}/status"))
        .bearer_auth("secret_token_123")
        .send()
        .await
        .unwrap();
    assert_eq!(status.status(), 200);

    let _ = tokio::fs::remove_dir_all(&tmp).await;
}

#[tokio::test]
async fn mcp_streamable_http_exposes_tools_resources_and_executes_create_production() {
    let (base, tmp) = spawn_test_server(Some("mcp_tok".into())).await;
    let client = reqwest::Client::new();

    // Initialize MCP session over Streamable HTTP
    let init_resp = client
        .post(format!("{base}/mcp"))
        .bearer_auth("mcp_tok")
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), 200);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("mcp-session-id header")
        .to_str()
        .unwrap()
        .to_string();

    // Send initialized notification
    let notif = client
        .post(format!("{base}/mcp"))
        .bearer_auth("mcp_tok")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await
        .unwrap();
    assert!(notif.status().is_success());

    // List tools
    let list_tools = client
        .post(format!("{base}/mcp"))
        .bearer_auth("mcp_tok")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(list_tools.status(), 200);
    let list_text = list_tools.text().await.unwrap();
    assert!(list_text.contains("create_production"));
    assert!(list_text.contains("render_shot"));
    assert!(list_text.contains("assemble_video"));
    assert!(list_text.contains("retry_failed_frames"));
    assert!(list_text.contains("assign_character_model"));
    assert!(list_text.contains("assign_environment_scene"));
    assert!(list_text.contains("add_audio_track"));

    // Call create_production via MCP
    let call_resp = client
        .post(format!("{base}/mcp"))
        .bearer_auth("mcp_tok")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "create_production",
                "arguments": {
                    "title": "Krishna in Vrindavan",
                    "creative_prompt": "Create a 60-second animated film featuring Krishna playing his flute in Vrindavan.",
                    "duration_seconds": 16,
                    "render_profile": "draft"
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(call_resp.status(), 200);
    let call_text = call_resp.text().await.unwrap();
    assert!(call_text.contains("Krishna in Vrindavan"));
    assert!(call_text.contains("vrindavan_forest"));

    let _ = tokio::fs::remove_dir_all(&tmp).await;
}
