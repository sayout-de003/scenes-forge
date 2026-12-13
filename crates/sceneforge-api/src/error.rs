use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;

use sceneforge_core::SceneForgeError;

#[derive(Serialize)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

#[derive(Serialize)]
pub struct ApiErrorDetail {
    pub code: &'static str,
    pub message: String,
}

pub struct ApiError(pub SceneForgeError);

impl From<SceneForgeError> for ApiError {
    fn from(value: SceneForgeError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            SceneForgeError::NotFound(_) => StatusCode::NOT_FOUND,
            SceneForgeError::Validation(_) => StatusCode::BAD_REQUEST,
            SceneForgeError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            SceneForgeError::Conflict(_) => StatusCode::CONFLICT,
            SceneForgeError::Compilation(_)
            | SceneForgeError::Asset(_)
            | SceneForgeError::Worker(_)
            | SceneForgeError::Media(_) => StatusCode::UNPROCESSABLE_ENTITY,
            SceneForgeError::Storage(_) | SceneForgeError::Internal(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let body = ApiErrorBody {
            error: ApiErrorDetail {
                code: self.0.code(),
                message: self.0.to_string(),
            },
        };
        (status, Json(body)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
