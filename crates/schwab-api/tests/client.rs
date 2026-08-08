use schwab_api::SchwabClient;
use serde::Serialize;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Serialize)]
struct Q {
    symbols: String,
}

#[tokio::test]
async fn get_json_sends_bearer_and_query_and_parses_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .and(query_param("symbols", "AAPL,MSFT"))
        .and(header("Authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "test-token".to_string());
    let body = client
        .get_json("/marketdata/v1/quotes", &Q { symbols: "AAPL,MSFT".to_string() })
        .await
        .unwrap();

    assert_eq!(body["AAPL"], serde_json::json!({}));
}

#[tokio::test]
async fn get_json_returns_unauthorized_on_401() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
            "errors": [{"id": "x", "status": "401", "title": "Unauthorized", "detail": "bad token"}]
        })))
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "expired".to_string());
    let err = client
        .get_json("/marketdata/v1/quotes", &Q { symbols: "AAPL".to_string() })
        .await
        .unwrap_err();

    assert!(matches!(err, schwab_api::SchwabApiError::Unauthorized));
}

#[tokio::test]
async fn post_json_location_returns_location_header_with_empty_body() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(
            ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/999"),
        )
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "test-token".to_string());
    let location = client
        .post_json_location("/trader/v1/accounts/HASH123/orders", &serde_json::json!({}))
        .await
        .unwrap();

    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/999".to_string()));
}

#[tokio::test]
async fn post_json_location_parses_error_detail_on_non_401_failure() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "errors": [{"id": "x", "status": "400", "title": "Bad Request", "detail": "Insufficient buying power"}]
        })))
        .mount(&server)
        .await;

    let client = SchwabClient::new(server.uri(), "test-token".to_string());
    let err = client
        .post_json_location("/trader/v1/accounts/HASH123/orders", &serde_json::json!({}))
        .await
        .unwrap_err();

    match err {
        schwab_api::SchwabApiError::Api { status, detail } => {
            assert_eq!(status, 400);
            assert_eq!(detail, "Insufficient buying power");
        }
        _ => panic!("Expected Api error, got {:?}", err),
    }
}
