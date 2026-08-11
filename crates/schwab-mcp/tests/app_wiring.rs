use schwab_mcp::config::AppConfig;
use std::collections::HashMap;

fn config_vars(database_url: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    vars.insert("SCHWAB_CLIENT_ID".to_string(), "cid".to_string());
    vars.insert("SCHWAB_CLIENT_SECRET".to_string(), "secret".to_string());
    vars.insert("SCHWAB_REDIRECT_URI".to_string(), "https://example.com/schwab/callback".to_string());
    vars.insert("COOKIE_ENCRYPTION_KEY".to_string(), "0".repeat(64));
    vars.insert("DATABASE_URL".to_string(), database_url.to_string());
    vars.insert("PUBLIC_BASE_URL".to_string(), "http://127.0.0.1:8788".to_string());
    vars
}

#[tokio::test]
async fn build_router_runs_migrations_and_serves_oauth_register() {
    let database_url = std::env::var("DATABASE_URL").expect("set DATABASE_URL to a running Postgres instance for this test");
    let config = AppConfig::from_map(&config_vars(&database_url)).unwrap();

    let router = schwab_mcp::build_router(&config).await.unwrap();

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let body = serde_json::json!({"redirect_uris": ["https://claude.example.com/cb"], "client_name": "Test"});
    let response = router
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
}

/// Guards the endpoint `[[http_service.checks]]` in `fly.toml` polls to gate a Fly.io
/// rolling deploy — without a real DB round-trip here, a deploy that boots the process
/// but can't reach Postgres would still report healthy and roll out.
#[tokio::test]
async fn health_check_round_trips_the_database() {
    let database_url = std::env::var("DATABASE_URL").expect("set DATABASE_URL to a running Postgres instance for this test");
    let config = AppConfig::from_map(&config_vars(&database_url)).unwrap();

    let router = schwab_mcp::build_router(&config).await.unwrap();

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let response =
        router.oneshot(Request::builder().method("GET").uri("/health").body(Body::empty()).unwrap()).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}
