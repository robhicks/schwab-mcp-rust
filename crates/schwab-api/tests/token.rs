use schwab_api::token::{exchange_code, refresh_token};
use wiremock::matchers::{body_string, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn basic_auth_header(id: &str, secret: &str) -> String {
    use base64::Engine;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{id}:{secret}")))
}

#[tokio::test]
async fn exchange_code_posts_form_body_with_basic_auth() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .and(header("Authorization", basic_auth_header("cid", "csecret").as_str()))
        .and(header("Content-Type", "application/x-www-form-urlencoded"))
        .and(body_string("grant_type=authorization_code&code=abc123&redirect_uri=https%3A%2F%2Fexample.com%2Fcallback"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at", "refresh_token": "rt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let http = reqwest::Client::new();
    let tokens = exchange_code(&http, &server.uri(), "cid", "csecret", "abc123", "https://example.com/callback")
        .await
        .unwrap();

    assert_eq!(tokens.access_token, "at");
    assert_eq!(tokens.refresh_token, "rt");
    assert_eq!(tokens.expires_in, 1800);
}

#[tokio::test]
async fn refresh_token_posts_grant_type_refresh_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/oauth/token"))
        .and(body_string("grant_type=refresh_token&refresh_token=oldrt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "newat", "refresh_token": "newrt", "expires_in": 1800, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let http = reqwest::Client::new();
    let tokens = refresh_token(&http, &server.uri(), "cid", "csecret", "oldrt").await.unwrap();

    assert_eq!(tokens.access_token, "newat");
}
