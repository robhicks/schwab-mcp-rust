use crate::auth::schwab::SchwabAuthConfig;
use crate::auth::util::generate_random_token;
use crate::storage::Storage;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tracing;

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
    pub schwab_config: SchwabAuthConfig,
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub redirect_uris: Vec<String>,
    pub client_name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uris: Vec<String>,
    pub client_name: String,
}

async fn register_client(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, axum::http::StatusCode> {
    let client_id = generate_random_token(16);
    let client_secret = generate_random_token(32);

    state
        .storage
        .insert_oauth_client(&client_id, &client_secret, &req.redirect_uris, &req.client_name)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "failed to insert oauth client during registration");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        })?;

    Ok(Json(RegisterResponse {
        client_id,
        client_secret,
        redirect_uris: req.redirect_uris,
        client_name: req.client_name,
    }))
}

pub fn provider_router(state: AppState) -> Router {
    Router::new().route("/oauth/register", post(register_client)).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[sqlx::test(migrations = "./migrations")]
    async fn register_creates_client_and_returns_credentials(pool: PgPool) {
        let state = AppState {
            storage: Storage::from_pool(pool),
            schwab_config: SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: "https://api.schwabapi.com".into(),
                api_base_url: "https://api.schwabapi.com".into(),
                state_key: [1u8; 32],
            },
        };
        let app = provider_router(state.clone());

        let body = serde_json::json!({
            "redirect_uris": ["https://claude.example.com/cb"],
            "client_name": "Claude Desktop"
        });
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/register")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let parsed: RegisterResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!parsed.client_id.is_empty());
        assert!(!parsed.client_secret.is_empty());
        assert_eq!(parsed.client_name, "Claude Desktop");

        let stored = state.storage.get_oauth_client(&parsed.client_id).await.unwrap().unwrap();
        assert_eq!(stored.client_secret, parsed.client_secret);
    }
}
