use crate::auth::pkce::verify_pkce;
use crate::auth::schwab::{build_schwab_authorize_url, handle_schwab_callback, SchwabAuthConfig};
use crate::auth::state::{encode_state, OAuthState};
use crate::auth::util::generate_random_token;
use crate::auth::AuthError;
use crate::storage::Storage;
use axum::extract::{Form, Query, State};
use axum::http::header::LOCATION;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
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

#[derive(Debug, Deserialize)]
pub struct AuthorizeQuery {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: Option<String>,
}

async fn authorize(State(state): State<AppState>, Query(q): Query<AuthorizeQuery>) -> Result<impl IntoResponse, AuthError> {
    if q.response_type != "code" {
        return Err(AuthError::InvalidRequest("response_type must be \"code\"".to_string()));
    }
    if q.code_challenge_method != "S256" {
        return Err(AuthError::InvalidRequest("code_challenge_method must be \"S256\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&q.client_id).await?.ok_or(AuthError::InvalidClient)?;
    if !client.redirect_uris.contains(&q.redirect_uri) {
        return Err(AuthError::InvalidClient);
    }

    let oauth_state = OAuthState {
        client_id: q.client_id,
        redirect_uri: q.redirect_uri,
        code_challenge: q.code_challenge,
        mcp_client_state: q.state,
    };
    let encoded = encode_state(&state.schwab_config.state_key, &oauth_state)?;
    let url = build_schwab_authorize_url(&state.schwab_config, &encoded);
    Ok((StatusCode::FOUND, [(LOCATION, url)]))
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: String,
    pub state: String,
}

async fn schwab_callback(State(state): State<AppState>, Query(q): Query<CallbackQuery>) -> Result<impl IntoResponse, AuthError> {
    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&state.schwab_config, &state.storage, &http, &q.code, &q.state).await?;

    let mut redirect_url = url::Url::parse(&result.redirect_uri).map_err(|e| AuthError::InvalidRequest(e.to_string()))?;
    redirect_url.query_pairs_mut().append_pair("code", &result.oauth_code);
    if let Some(mcp_state) = &result.mcp_client_state {
        redirect_url.query_pairs_mut().append_pair("state", mcp_state);
    }
    Ok((StatusCode::FOUND, [(LOCATION, redirect_url.to_string())]))
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    pub code: String,
    pub redirect_uri: String,
    pub client_id: String,
    pub client_secret: String,
    pub code_verifier: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
}

const MCP_TOKEN_LIFETIME_SECS: i64 = 60 * 60 * 24 * 365;

async fn token(State(state): State<AppState>, Form(req): Form<TokenRequest>) -> Result<Json<TokenResponse>, AuthError> {
    if req.grant_type != "authorization_code" {
        return Err(AuthError::InvalidRequest("grant_type must be \"authorization_code\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&req.client_id).await?.ok_or(AuthError::InvalidClient)?;
    let secrets_match: bool = client.client_secret.as_bytes().ct_eq(req.client_secret.as_bytes()).into();
    if !secrets_match {
        return Err(AuthError::InvalidClient);
    }

    let code = state.storage.take_oauth_code(&req.code).await?.ok_or(AuthError::InvalidCode)?;
    if code.client_id != req.client_id || code.redirect_uri != req.redirect_uri {
        return Err(AuthError::InvalidCode);
    }
    if !verify_pkce(&req.code_verifier, &code.code_challenge) {
        return Err(AuthError::InvalidPkce);
    }

    let token_value = generate_random_token(32);
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(MCP_TOKEN_LIFETIME_SECS);
    state
        .storage
        .insert_mcp_token(&crate::storage::McpToken {
            token: token_value.clone(),
            client_id: req.client_id,
            schwab_user_id: code.schwab_user_id,
            expires_at,
        })
        .await?;

    Ok(Json(TokenResponse { access_token: token_value, token_type: "Bearer".to_string(), expires_in: MCP_TOKEN_LIFETIME_SECS }))
}

pub fn provider_router(state: AppState) -> Router {
    Router::new()
        .route("/oauth/register", post(register_client))
        .route("/oauth/authorize", get(authorize))
        .route("/schwab/callback", get(schwab_callback))
        .route("/oauth/token", post(token))
        .with_state(state)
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

    use crate::auth::pkce::code_challenge_s256;
    use crate::auth::state::decode_and_verify_state;
    use wiremock::matchers::{method as wm_method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn seed_client(storage: &Storage) -> (String, String) {
        let client_id = "mcp-client-1".to_string();
        let client_secret = "mcp-secret".to_string();
        storage
            .insert_oauth_client(&client_id, &client_secret, &["https://claude.example.com/cb".to_string()], "Claude")
            .await
            .unwrap();
        (client_id, client_secret)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_redirects_to_schwab_with_encoded_state(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, _) = seed_client(&storage).await;
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config: schwab_config.clone() });

        let verifier = "test-verifier-value-that-is-long-enough";
        let challenge = code_challenge_s256(verifier);
        let uri = format!(
            "/oauth/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=client-csrf-1"
        );

        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::FOUND);
        let location = response.headers().get("Location").unwrap().to_str().unwrap();
        assert!(location.starts_with("https://api.schwabapi.com/v1/oauth/authorize?"));

        let encoded_state = url::Url::parse(location)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .to_string();
        let decoded = decode_and_verify_state(&schwab_config.state_key, &encoded_state).unwrap();
        assert_eq!(decoded.client_id, client_id);
        assert_eq!(decoded.code_challenge, challenge);
        assert_eq!(decoded.mcp_client_state, Some("client-csrf-1".to_string()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_rejects_unknown_client(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x&code_challenge_method=S256";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn full_flow_authorize_callback_token_issues_bearer_token(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(wm_method("POST"))
            .and(wm_path("/v1/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
            })))
            .mount(&schwab_server)
            .await;
        Mock::given(wm_method("GET"))
            .and(wm_path("/trader/v1/userPreference"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accounts": [], "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}], "offers": []
            })))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: schwab_server.uri(),
            api_base_url: schwab_server.uri(),
            state_key: [4u8; 32],
        };
        let app_state = AppState { storage: storage.clone(), schwab_config: schwab_config.clone() };

        let verifier = "test-verifier-value-that-is-long-enough";
        let challenge = code_challenge_s256(verifier);
        let authorize_uri = format!(
            "/oauth/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=client-csrf-1"
        );
        let authorize_resp = provider_router(app_state.clone())
            .oneshot(Request::builder().uri(authorize_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let schwab_redirect = authorize_resp.headers().get("Location").unwrap().to_str().unwrap().to_string();
        let encoded_state = url::Url::parse(&schwab_redirect).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();

        let callback_uri = format!("/schwab/callback?code=schwab-auth-code&state={encoded_state}");
        let callback_resp = provider_router(app_state.clone())
            .oneshot(Request::builder().uri(callback_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(callback_resp.status(), StatusCode::FOUND);
        let final_redirect = callback_resp.headers().get("Location").unwrap().to_str().unwrap().to_string();
        let final_url = url::Url::parse(&final_redirect).unwrap();
        assert_eq!(final_url.origin().unicode_serialization() + final_url.path(), "https://claude.example.com/cb");
        let oauth_code = final_url.query_pairs().find(|(k, _)| k == "code").unwrap().1.to_string();

        let token_body = format!(
            "grant_type=authorization_code&code={oauth_code}&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier={verifier}"
        );
        let token_resp = provider_router(app_state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(token_resp.status(), StatusCode::OK);
        let bytes = token_resp.into_body().collect().await.unwrap().to_bytes();
        let parsed: super::TokenResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!parsed.access_token.is_empty());

        let valid = storage.get_valid_mcp_token(&parsed.access_token).await.unwrap().unwrap();
        assert_eq!(valid.schwab_user_id, "SCHWAB-USER-1");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn token_rejects_wrong_code_verifier(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        storage
            .insert_oauth_code(&crate::storage::OAuthCode {
                code: "code1".into(),
                client_id: client_id.clone(),
                redirect_uri: "https://claude.example.com/cb".into(),
                code_challenge: code_challenge_s256("correct-verifier"),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            })
            .await
            .unwrap();
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let token_body = format!(
            "grant_type=authorization_code&code=code1&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier=wrong-verifier"
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn token_error_body_reports_invalid_grant_for_wrong_verifier(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let (client_id, client_secret) = seed_client(&storage).await;
        storage
            .insert_oauth_code(&crate::storage::OAuthCode {
                code: "code1".into(),
                client_id: client_id.clone(),
                redirect_uri: "https://claude.example.com/cb".into(),
                code_challenge: code_challenge_s256("correct-verifier"),
                schwab_user_id: "SCHWAB-USER-1".into(),
                expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            })
            .await
            .unwrap();
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let token_body = format!(
            "grant_type=authorization_code&code=code1&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id={client_id}&client_secret={client_secret}&code_verifier=wrong-verifier"
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oauth/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(Body::from(token_body))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_grant");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_error_body_reports_invalid_client_for_unknown_client(pool: PgPool) {
        let storage = Storage::from_pool(pool);
        let schwab_config = SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        };
        let app = provider_router(AppState { storage, schwab_config });

        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x&code_challenge_method=S256";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_client");
    }
}
