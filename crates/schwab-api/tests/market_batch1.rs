use schwab_api::market::*;
use schwab_api::SchwabClient;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client_for(server: &MockServer) -> SchwabClient {
    SchwabClient::new(server.uri(), "tok".to_string())
}

#[tokio::test]
async fn get_quotes_hits_quotes_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/quotes"))
        .and(query_param("symbols", "AAPL,MSFT"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}, "MSFT": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_quotes(&client, GetQuotesParams { symbols: "AAPL,MSFT".into(), fields: None, indicative: None })
        .await
        .unwrap();
    assert!(data.get("AAPL").is_some());
}

#[tokio::test]
async fn get_quote_by_symbol_id_hits_symbol_scoped_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/AAPL/quotes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_quote_by_symbol_id(&client, GetQuoteBySymbolIdParams { symbol_id: "AAPL".into(), fields: None })
        .await
        .unwrap();
    assert!(data.get("AAPL").is_some());
}

#[tokio::test]
async fn search_instruments_hits_instruments_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/instruments"))
        .and(query_param("symbol", "AAPL"))
        .and(query_param("projection", "symbol-search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = search_instruments(&client, SearchInstrumentsParams { symbol: "AAPL".into(), projection: "symbol-search".into() })
        .await
        .unwrap();
    assert!(data.get("instruments").is_some());
}

#[tokio::test]
async fn get_instrument_by_cusip_hits_cusip_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/instruments/037833100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    let data = get_instrument_by_cusip(&client, GetInstrumentByCusipParams { cusip_id: "037833100".into() })
        .await
        .unwrap();
    assert!(data.get("instruments").is_some());
}

#[tokio::test]
async fn get_market_hours_hits_markets_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/markets"))
        .and(query_param("markets", "equity,option"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_market_hours(&client, GetMarketHoursParams { markets: "equity,option".into(), date: None })
        .await
        .unwrap();
}

#[tokio::test]
async fn get_market_hours_by_market_id_hits_scoped_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/marketdata/v1/markets/equity"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let client = client_for(&server).await;
    get_market_hours_by_market_id(&client, GetMarketHoursByMarketIdParams { market_id: "equity".into(), date: None })
        .await
        .unwrap();
}
