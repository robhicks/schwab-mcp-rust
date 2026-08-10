use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

pub mod middleware;
pub mod pkce;
pub mod provider;
pub mod schwab;
pub mod state;
pub mod util;

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub schwab_user_id: String,
}

tokio::task_local! {
    pub static CURRENT_AUTH: AuthContext;
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("invalid or tampered state parameter")]
    InvalidState,
    #[error("schwab api error: {0}")]
    Schwab(#[from] schwab_api::SchwabApiError),
    #[error("storage error: {0}")]
    Storage(#[from] sqlx::Error),
    #[error("invalid client credentials")]
    InvalidClient,
    #[error("invalid or expired authorization code")]
    InvalidCode,
    #[error("pkce verification failed")]
    InvalidPkce,
    #[error("unexpected response shape from Schwab: {0}")]
    SchwabResponseShape(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OAuthErrorBody {
    pub error: String,
    pub error_description: String,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        // Only these three variants indicate a real incident (a storage failure, or Schwab
        // itself misbehaving) worth error-level logging; the rest are normal 4xx client
        // traffic (bad requests, unknown clients, expired/invalid codes) and are left alone.
        let (status, error) = match &self {
            AuthError::InvalidRequest(_) | AuthError::InvalidState => (StatusCode::BAD_REQUEST, "invalid_request"),
            AuthError::InvalidClient => (StatusCode::UNAUTHORIZED, "invalid_client"),
            AuthError::InvalidCode | AuthError::InvalidPkce => (StatusCode::BAD_REQUEST, "invalid_grant"),
            AuthError::Storage(_) => {
                tracing::error!(error = %self, "oauth request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "server_error")
            }
            AuthError::Schwab(_) => {
                tracing::error!(error = %self, "oauth request failed");
                (StatusCode::BAD_GATEWAY, "server_error")
            }
            AuthError::SchwabResponseShape(_) => {
                tracing::error!(error = %self, "oauth request failed");
                (StatusCode::BAD_GATEWAY, "server_error")
            }
        };
        (status, Json(OAuthErrorBody { error: error.to_string(), error_description: self.to_string() })).into_response()
    }
}
