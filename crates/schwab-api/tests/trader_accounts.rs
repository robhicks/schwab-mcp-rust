use schwab_api::trader::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_accounts_hits_accounts_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{"securitiesAccount": {}}])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_accounts(&client, GetAccountsParams { fields: None }).await.unwrap();
    assert!(data.as_array().unwrap().len() == 1);
}

#[tokio::test]
async fn get_account_numbers_deserializes_hash_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/accountNumbers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"accountNumber": "12345678", "hashValue": "HASH123"}
        ])))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_account_numbers(&client).await.unwrap();
    assert_eq!(data[0].account_number, "12345678");
    assert_eq!(data[0].hash_value, "HASH123");
}

#[tokio::test]
async fn get_account_hits_scoped_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trader/v1/accounts/HASH123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"securitiesAccount": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_account(&client, GetAccountParams { account_number: "HASH123".into(), fields: None })
        .await
        .unwrap();
    assert!(data.get("securitiesAccount").is_some());
}
