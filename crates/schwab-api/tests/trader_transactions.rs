use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_transactions_hits_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/transactions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_transactions(
        &client,
        GetTransactionsParams { account_number: "HASH123".into(), start_date: "2026-01-01T00:00:00Z".into(), end_date: "2026-02-01T00:00:00Z".into(), symbol: None, types: "TRADE".into() },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn get_transaction_hits_transaction_id_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123/transactions/999"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"activityId": 999})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_transaction(&client, GetTransactionParams { account_number: "HASH123".into(), transaction_id: 999 })
        .await
        .unwrap();
    assert_eq!(data["activityId"], 999);
}

#[tokio::test]
async fn get_user_preference_hits_userpreference_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/userPreference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"accounts": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_user_preference(&client).await.unwrap();
    assert!(data.get("accounts").is_some());
}
