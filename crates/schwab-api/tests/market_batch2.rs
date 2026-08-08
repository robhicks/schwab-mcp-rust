use schwab_api::market::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_movers_hits_scoped_movers_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/movers/$SPX"))
        .and(query_param("sort", "up"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"screeners": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_movers(&client, GetMoversParams { symbol_id: "$SPX".into(), sort: "up".into(), frequency: None })
        .await
        .unwrap();
    assert!(data.get("screeners").is_some());
}

#[tokio::test]
async fn get_option_chain_hits_chains_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/chains"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"symbol": "AAPL"})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_option_chain(
        &client,
        GetOptionChainParams {
            symbol: "AAPL".into(),
            contract_type: None,
            strike_count: None,
            include_underlying_quote: None,
            strategy: None,
            interval: None,
            strike: None,
            range: None,
            from_date: None,
            to_date: None,
            volatility: None,
            underlying_price: None,
            interest_rate: None,
            days_to_expiration: None,
            exp_month: None,
            option_type: None,
            entitlement: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(data["symbol"], "AAPL");
}

#[tokio::test]
async fn get_option_expiration_chain_hits_expirationchain_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/expirationchain"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"expirationList": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_option_expiration_chain(&client, GetOptionExpirationChainParams { symbol: "AAPL".into() })
        .await
        .unwrap();
    assert!(data.get("expirationList").is_some());
}

#[tokio::test]
async fn get_price_history_hits_pricehistory_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/pricehistory"))
        .and(query_param("symbol", "AAPL"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"candles": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_price_history(
        &client,
        GetPriceHistoryParams {
            symbol: "AAPL".into(),
            period_type: None,
            period: None,
            frequency_type: None,
            frequency: None,
            start_date: None,
            end_date: None,
            need_extended_hours_data: None,
            need_previous_close: None,
        },
    )
    .await
    .unwrap();
    assert!(data.get("candles").is_some());
}
