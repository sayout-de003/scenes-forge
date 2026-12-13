use axum::{
    extract::{Request, State},
    http::header,
    middleware::Next,
    response::Response,
};
use sha2::{Digest, Sha256};

use sceneforge_core::SceneForgeError;
use sceneforge_render::workers::verify_worker_token;

use crate::{error::ApiError, state::AppState};

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn extract_bearer(req: &Request) -> Option<&str> {
    req.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .or_else(|| {
            // Browsers cannot attach headers to <img>/<video>/download links,
            // and some MCP clients (ChatGPT connectors) cannot send custom
            // headers: accept `?access_token=` on GET requests and on /mcp.
            if req.method() != axum::http::Method::GET && !req.uri().path().starts_with("/mcp") {
                return None;
            }
            req.uri()
                .query()?
                .split('&')
                .find_map(|kv| kv.strip_prefix("access_token="))
                .filter(|t| !t.is_empty())
        })
}

/// Verify API bearer token when `SCENEFORGE_API_TOKEN` is configured.
pub async fn require_api_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if let Some(ref expected) = state.config.api_token {
        let provided = extract_bearer(&req).ok_or_else(|| {
            SceneForgeError::Unauthorized("missing Authorization: Bearer token".into())
        })?;
        let mut h1 = Sha256::new();
        h1.update(expected.as_bytes());
        let mut h2 = Sha256::new();
        h2.update(provided.as_bytes());
        if !constant_time_eq(&h1.finalize(), &h2.finalize()) {
            return Err(ApiError(SceneForgeError::Unauthorized(
                "invalid bearer token".into(),
            )));
        }
    }
    Ok(next.run(req).await)
}

/// Verify either a registered worker token (`X-Worker-Id` + Bearer token) or the master API token.
pub async fn require_worker_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let bearer = extract_bearer(&req);
    if let Some(ref expected) = state.config.api_token {
        if let Some(tok) = bearer {
            let mut h1 = Sha256::new();
            h1.update(expected.as_bytes());
            let mut h2 = Sha256::new();
            h2.update(tok.as_bytes());
            if constant_time_eq(&h1.finalize(), &h2.finalize()) {
                return Ok(next.run(req).await);
            }
        }
    }

    let worker_id = req
        .headers()
        .get("X-Worker-Id")
        .and_then(|v| v.to_str().ok());

    match (worker_id, bearer) {
        (Some(wid), Some(tok)) => {
            if verify_worker_token(&state.engine.db, wid, tok)
                .await
                .map_err(ApiError)?
            {
                Ok(next.run(req).await)
            } else {
                Err(ApiError(SceneForgeError::Unauthorized(
                    "invalid worker token".into(),
                )))
            }
        }
        _ => {
            if state.config.api_token.is_none() {
                Ok(next.run(req).await)
            } else {
                Err(ApiError(SceneForgeError::Unauthorized(
                    "worker authentication required (X-Worker-Id + Bearer token)".into(),
                )))
            }
        }
    }
}
