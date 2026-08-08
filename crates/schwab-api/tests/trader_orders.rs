use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_orders_hits_orders_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_orders(
        &client,
        GetOrdersParams { max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn get_orders_by_account_number_hits_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_orders_by_account_number(
        &client,
        GetOrdersByAccountNumberParams { account_number: "HASH123".into(), max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn place_order_returns_location_header() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/trader/v1/accounts/HASH123/orders"))
        .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/42"))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let location = place_order(&client, PlaceOrderParams { account_number: "HASH123".into(), order: serde_json::json!({}) })
        .await
        .unwrap();
    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/42".to_string()));
}

#[tokio::test]
async fn get_order_hits_order_id_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"orderId": 42})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_order(&client, GetOrderParams { account_number: "HASH123".into(), order_id: 42 }).await.unwrap();
    assert_eq!(data["orderId"], 42);
}

#[tokio::test]
async fn cancel_order_sends_delete() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    cancel_order(&client, CancelOrderParams { account_number: "HASH123".into(), order_id: 42 }).await.unwrap();
}

#[tokio::test]
async fn replace_order_sends_put_and_returns_location() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/trader/v1/accounts/HASH123/orders/42"))
        .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/43"))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let location = replace_order(
        &client,
        ReplaceOrderParams { account_number: "HASH123".into(), order_id: 42, order: serde_json::json!({}) },
    )
    .await
    .unwrap();
    assert_eq!(location, Some("/trader/v1/accounts/HASH123/orders/43".to_string()));
}
