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
    /// Shared client for outbound HTTP calls this router makes itself (currently just the
    /// Schwab token exchange in `schwab_callback`), reused instead of building a fresh
    /// `reqwest::Client` — and paying for a fresh TLS handshake — per request.
    pub http: reqwest::Client,
    /// This server's own externally-reachable base URL, used as the OAuth `issuer` in the
    /// RFC 8414/9728 discovery documents served below.
    pub public_base_url: String,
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

// Every field here is semantically required by the OAuth authorize request, but is typed
// `Option<String>` and validated by hand in `authorize` below rather than left non-optional.
// A non-optional field that's missing or the wrong type causes axum's `Query` extractor to
// reject the request *before* the handler runs, producing a bare non-JSON rejection body
// instead of the structured `{"error": ..., "error_description": ...}` shape every other
// failure mode in this router uses (via `AuthError`'s `IntoResponse` impl).
#[derive(Debug, Deserialize)]
pub struct AuthorizeQuery {
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub response_type: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub state: Option<String>,
}

async fn authorize(State(state): State<AppState>, Query(q): Query<AuthorizeQuery>) -> Result<impl IntoResponse, AuthError> {
    let client_id = q.client_id.ok_or_else(|| AuthError::InvalidRequest("missing client_id".to_string()))?;
    let redirect_uri = q.redirect_uri.ok_or_else(|| AuthError::InvalidRequest("missing redirect_uri".to_string()))?;
    let response_type = q.response_type.ok_or_else(|| AuthError::InvalidRequest("missing response_type".to_string()))?;
    let code_challenge = q.code_challenge.ok_or_else(|| AuthError::InvalidRequest("missing code_challenge".to_string()))?;
    let code_challenge_method =
        q.code_challenge_method.ok_or_else(|| AuthError::InvalidRequest("missing code_challenge_method".to_string()))?;

    if response_type != "code" {
        return Err(AuthError::InvalidRequest("response_type must be \"code\"".to_string()));
    }
    if code_challenge_method != "S256" {
        return Err(AuthError::InvalidRequest("code_challenge_method must be \"S256\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&client_id).await?.ok_or(AuthError::InvalidClient)?;
    if !client.redirect_uris.contains(&redirect_uri) {
        return Err(AuthError::InvalidClient);
    }

    let oauth_state = OAuthState { client_id, redirect_uri, code_challenge, mcp_client_state: q.state };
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
    let result = handle_schwab_callback(&state.schwab_config, &state.storage, &state.http, &q.code, &q.state).await?;

    let mut redirect_url = url::Url::parse(&result.redirect_uri).map_err(|e| AuthError::InvalidRequest(e.to_string()))?;
    redirect_url.query_pairs_mut().append_pair("code", &result.oauth_code);
    if let Some(mcp_state) = &result.mcp_client_state {
        redirect_url.query_pairs_mut().append_pair("state", mcp_state);
    }
    Ok((StatusCode::FOUND, [(LOCATION, redirect_url.to_string())]))
}

// As with `AuthorizeQuery` above: every field is semantically required, but typed
// `Option<String>` and validated by hand in `token` below so a missing/malformed field
// produces the router's structured `{"error": ..., "error_description": ...}` body instead
// of axum's default `Form` extractor rejection.
#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub grant_type: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub code_verifier: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
}

const MCP_TOKEN_LIFETIME_SECS: i64 = 60 * 60 * 24 * 365;

async fn token(State(state): State<AppState>, Form(req): Form<TokenRequest>) -> Result<Json<TokenResponse>, AuthError> {
    let grant_type = req.grant_type.ok_or_else(|| AuthError::InvalidRequest("missing grant_type".to_string()))?;
    let code = req.code.ok_or_else(|| AuthError::InvalidRequest("missing code".to_string()))?;
    let redirect_uri = req.redirect_uri.ok_or_else(|| AuthError::InvalidRequest("missing redirect_uri".to_string()))?;
    let client_id = req.client_id.ok_or_else(|| AuthError::InvalidRequest("missing client_id".to_string()))?;
    let client_secret = req.client_secret.ok_or_else(|| AuthError::InvalidRequest("missing client_secret".to_string()))?;
    let code_verifier = req.code_verifier.ok_or_else(|| AuthError::InvalidRequest("missing code_verifier".to_string()))?;

    if grant_type != "authorization_code" {
        return Err(AuthError::InvalidRequest("grant_type must be \"authorization_code\"".to_string()));
    }
    let client = state.storage.get_oauth_client(&client_id).await?.ok_or(AuthError::InvalidClient)?;
    let secrets_match: bool = client.client_secret.as_bytes().ct_eq(client_secret.as_bytes()).into();
    if !secrets_match {
        return Err(AuthError::InvalidClient);
    }

    let oauth_code = state.storage.take_oauth_code(&code).await?.ok_or(AuthError::InvalidCode)?;
    if oauth_code.client_id != client_id || oauth_code.redirect_uri != redirect_uri {
        return Err(AuthError::InvalidCode);
    }
    if !verify_pkce(&code_verifier, &oauth_code.code_challenge) {
        return Err(AuthError::InvalidPkce);
    }

    let token_value = generate_random_token(32);
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(MCP_TOKEN_LIFETIME_SECS);
    state
        .storage
        .insert_mcp_token(&crate::storage::McpToken {
            token: token_value.clone(),
            client_id,
            schwab_user_id: oauth_code.schwab_user_id,
            expires_at,
        })
        .await?;

    Ok(Json(TokenResponse { access_token: token_value, token_type: "Bearer".to_string(), expires_in: MCP_TOKEN_LIFETIME_SECS }))
}

/// RFC 8414 authorization server metadata, served at the well-known path a compliant OAuth
/// client (e.g. Claude Desktop/Claude.ai) probes to discover our endpoints instead of having
/// them hardcoded.
#[derive(Debug, Serialize)]
pub struct OAuthAuthorizationServerMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
    pub code_challenge_methods_supported: Vec<String>,
    pub grant_types_supported: Vec<String>,
    pub response_types_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
}

async fn oauth_authorization_server_metadata(State(state): State<AppState>) -> Json<OAuthAuthorizationServerMetadata> {
    let issuer = state.public_base_url;
    Json(OAuthAuthorizationServerMetadata {
        authorization_endpoint: format!("{issuer}/oauth/authorize"),
        token_endpoint: format!("{issuer}/oauth/token"),
        registration_endpoint: format!("{issuer}/oauth/register"),
        code_challenge_methods_supported: vec!["S256".to_string()],
        grant_types_supported: vec!["authorization_code".to_string()],
        response_types_supported: vec!["code".to_string()],
        // RFC 8414 defaults this to `client_secret_basic` when omitted, but `token()` only
        // reads credentials from the form body (`client_secret_post`), not the Authorization
        // header — declare it explicitly so a spec-following client doesn't pick the wrong one.
        token_endpoint_auth_methods_supported: vec!["client_secret_post".to_string()],
        issuer,
    })
}

/// RFC 9728 protected resource metadata, served at the well-known path a compliant OAuth
/// client uses (often via the `WWW-Authenticate` header on a 401 — see
/// `auth::middleware::bearer_auth`) to find which authorization server(s) protect this
/// resource (`/mcp`).
#[derive(Debug, Serialize)]
pub struct OAuthProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
}

async fn oauth_protected_resource_metadata(State(state): State<AppState>) -> Json<OAuthProtectedResourceMetadata> {
    Json(OAuthProtectedResourceMetadata {
        resource: format!("{}/mcp", state.public_base_url),
        authorization_servers: vec![state.public_base_url],
    })
}

pub fn provider_router(state: AppState) -> Router {
    Router::new()
        .route("/oauth/register", post(register_client))
        .route("/oauth/authorize", get(authorize))
        .route("/schwab/callback", get(schwab_callback))
        .route("/oauth/token", post(token))
        .route("/.well-known/oauth-authorization-server", get(oauth_authorization_server_metadata))
        .route("/.well-known/oauth-protected-resource", get(oauth_protected_resource_metadata))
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

    const TEST_ISSUER: &str = "https://schwab-mcp.example.com";

    fn test_app_state(storage: Storage, schwab_config: SchwabAuthConfig) -> AppState {
        AppState { storage, schwab_config, http: crate::http_client::build_client(), public_base_url: TEST_ISSUER.to_string() }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_creates_client_and_returns_credentials(pool: PgPool) {
        let state = test_app_state(
            Storage::from_pool(pool),
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: "https://api.schwabapi.com".into(),
                api_base_url: "https://api.schwabapi.com".into(),
                state_key: [1u8; 32],
            },
        );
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
        let app = provider_router(test_app_state(storage, schwab_config.clone()));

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
        let app = provider_router(test_app_state(storage, schwab_config));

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
        let app_state = test_app_state(storage.clone(), schwab_config.clone());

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
        let app = provider_router(test_app_state(storage, schwab_config));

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
        let app = provider_router(test_app_state(storage, schwab_config));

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
        let app = provider_router(test_app_state(storage, schwab_config));

        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x&code_challenge_method=S256";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_client");
    }

    fn default_schwab_config() -> SchwabAuthConfig {
        SchwabAuthConfig {
            client_id: "schwab-cid".into(),
            client_secret: "schwab-secret".into(),
            redirect_uri: "https://our-server.example.com/schwab/callback".into(),
            oauth_base_url: "https://api.schwabapi.com".into(),
            api_base_url: "https://api.schwabapi.com".into(),
            state_key: [4u8; 32],
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn oauth_authorization_server_metadata_has_well_formed_shape(pool: PgPool) {
        let app = provider_router(test_app_state(Storage::from_pool(pool), default_schwab_config()));

        let response = app
            .oneshot(Request::builder().uri("/.well-known/oauth-authorization-server").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["issuer"], TEST_ISSUER);
        assert_eq!(json["authorization_endpoint"], format!("{TEST_ISSUER}/oauth/authorize"));
        assert_eq!(json["token_endpoint"], format!("{TEST_ISSUER}/oauth/token"));
        assert_eq!(json["registration_endpoint"], format!("{TEST_ISSUER}/oauth/register"));
        assert_eq!(json["code_challenge_methods_supported"], serde_json::json!(["S256"]));
        assert_eq!(json["grant_types_supported"], serde_json::json!(["authorization_code"]));
        assert_eq!(json["response_types_supported"], serde_json::json!(["code"]));
        assert_eq!(json["token_endpoint_auth_methods_supported"], serde_json::json!(["client_secret_post"]));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn oauth_protected_resource_metadata_has_well_formed_shape(pool: PgPool) {
        let app = provider_router(test_app_state(Storage::from_pool(pool), default_schwab_config()));

        let response = app
            .oneshot(Request::builder().uri("/.well-known/oauth-protected-resource").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["resource"], format!("{TEST_ISSUER}/mcp"));
        assert_eq!(json["authorization_servers"], serde_json::json!([TEST_ISSUER]));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authorize_missing_required_query_param_returns_structured_oauth_error(pool: PgPool) {
        let app = provider_router(test_app_state(Storage::from_pool(pool), default_schwab_config()));

        // `code_challenge_method` is entirely absent from the query string (not just
        // empty) — before this fix, axum's `Query` extractor would reject this before the
        // `authorize` handler ever ran, producing a bare non-JSON body.
        let uri = "/oauth/authorize?client_id=unknown&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&response_type=code&code_challenge=x";
        let response = app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: crate::auth::OAuthErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.error, "invalid_request");
        assert!(body.error_description.contains("code_challenge_method"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn token_missing_required_form_field_returns_structured_oauth_error(pool: PgPool) {
        let app = provider_router(test_app_state(Storage::from_pool(pool), default_schwab_config()));

        // `code_verifier` is entirely absent from the form body — before this fix, axum's
        // `Form` extractor would reject this before the `token` handler ever ran.
        let token_body = "grant_type=authorization_code&code=abc&redirect_uri=https%3A%2F%2Fclaude.example.com%2Fcb&client_id=cid&client_secret=secret";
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
        assert_eq!(body.error, "invalid_request");
        assert!(body.error_description.contains("code_verifier"));
    }
}
