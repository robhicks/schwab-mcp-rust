use schwab_mcp::auth::schwab::{build_schwab_authorize_url, handle_schwab_callback, SchwabAuthConfig};
use schwab_mcp::auth::state::{encode_state, OAuthState};
use schwab_mcp::auth::AuthError;
use schwab_mcp::storage::Storage;
use sqlx::PgPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config_for(server: &MockServer) -> SchwabAuthConfig {
    SchwabAuthConfig {
        client_id: "schwab-cid".into(),
        client_secret: "schwab-secret".into(),
        redirect_uri: "https://our-server.example.com/schwab/callback".into(),
        oauth_base_url: server.uri(),
        api_base_url: server.uri(),
        state_key: [3u8; 32],
    }
}

#[test]
fn authorize_url_includes_client_id_and_state() {
    let config = SchwabAuthConfig {
        client_id: "schwab-cid".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://our-server.example.com/schwab/callback".into(),
        oauth_base_url: "https://api.schwabapi.com".into(),
        api_base_url: "https://api.schwabapi.com".into(),
        state_key: [1u8; 32],
    };
    let url = build_schwab_authorize_url(&config, "encoded-state-value");
    assert!(url.starts_with("https://api.schwabapi.com/v1/oauth/authorize?"));
    assert!(url.contains("client_id=schwab-cid"));
    assert!(url.contains("response_type=code"));
    assert!(url.contains("state=encoded-state-value"));
    assert!(url.contains(&format!(
        "redirect_uri={}",
        urlencoding::encode("https://our-server.example.com/schwab/callback")
    )));
}

#[sqlx::test(migrations = "../../crates/schwab-mcp/migrations")]
async fn callback_exchanges_code_resolves_user_and_mints_oauth_code(pool: PgPool) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "accounts": [],
            "streamerInfo": [{"schwabClientCustomerId": "SCHWAB-USER-1"}],
            "offers": []
        })))
        .mount(&server)
        .await;

    let storage = Storage::from_pool(pool);
    storage
        .insert_oauth_client("mcp-client-1", "mcp-secret", &["https://claude.example.com/cb".to_string()], "Claude")
        .await
        .unwrap();

    let config = config_for(&server);
    let state = OAuthState {
        client_id: "mcp-client-1".into(),
        redirect_uri: "https://claude.example.com/cb".into(),
        code_challenge: "challenge123".into(),
        mcp_client_state: Some("client-csrf".into()),
    };
    let encoded_state = encode_state(&config.state_key, &state).unwrap();

    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&config, &storage, &http, "schwab-auth-code", &encoded_state)
        .await
        .unwrap();

    assert_eq!(result.redirect_uri, "https://claude.example.com/cb");
    assert_eq!(result.mcp_client_state, Some("client-csrf".to_string()));

    let taken = storage.take_oauth_code(&result.oauth_code).await.unwrap().unwrap();
    assert_eq!(taken.client_id, "mcp-client-1");
    assert_eq!(taken.schwab_user_id, "SCHWAB-USER-1");
    assert_eq!(taken.code_challenge, "challenge123");

    let tokens = storage.get_schwab_tokens("SCHWAB-USER-1").await.unwrap().unwrap();
    assert_eq!(tokens.access_token, "at");
    assert_eq!(tokens.refresh_token, "rt");
}

#[sqlx::test(migrations = "../../crates/schwab-mcp/migrations")]
async fn callback_rejects_tampered_state(pool: PgPool) {
    let server = MockServer::start().await;
    let storage = Storage::from_pool(pool);
    let config = config_for(&server);

    let result = handle_schwab_callback(&config, &storage, &reqwest::Client::new(), "any-code", "not-a-valid-state")
        .await;

    assert!(result.is_err());
}

#[sqlx::test(migrations = "../../crates/schwab-mcp/migrations")]
async fn callback_returns_schwab_response_shape_when_missing_streamer_info(pool: PgPool) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "accounts": [],
            "streamerInfo": [],
            "offers": []
        })))
        .mount(&server)
        .await;

    let storage = Storage::from_pool(pool);
    storage
        .insert_oauth_client("mcp-client-1", "mcp-secret", &["https://claude.example.com/cb".to_string()], "Claude")
        .await
        .unwrap();

    let config = config_for(&server);
    let state = OAuthState {
        client_id: "mcp-client-1".into(),
        redirect_uri: "https://claude.example.com/cb".into(),
        code_challenge: "challenge123".into(),
        mcp_client_state: Some("client-csrf".into()),
    };
    let encoded_state = encode_state(&config.state_key, &state).unwrap();

    let http = reqwest::Client::new();
    let result = handle_schwab_callback(&config, &storage, &http, "schwab-auth-code", &encoded_state)
        .await;

    assert!(matches!(result, Err(AuthError::SchwabResponseShape(_))));
}
