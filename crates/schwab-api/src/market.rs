use crate::client::SchwabClient;
use crate::error::SchwabApiError;
use serde::Serialize;
use serde_json::Value;

const BASE: &str = "/marketdata/v1";

#[derive(Debug, Serialize)]
pub struct GetQuotesParams {
    pub symbols: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indicative: Option<bool>,
}

pub async fn get_quotes(client: &SchwabClient, params: GetQuotesParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/quotes"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetQuoteBySymbolIdParams {
    #[serde(skip)]
    pub symbol_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_quote_by_symbol_id(
    client: &SchwabClient,
    params: GetQuoteBySymbolIdParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/{}/quotes", params.symbol_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
pub struct SearchInstrumentsParams {
    pub symbol: String,
    pub projection: String,
}

pub async fn search_instruments(client: &SchwabClient, params: SearchInstrumentsParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/instruments"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetInstrumentByCusipParams {
    #[serde(skip)]
    pub cusip_id: String,
}

pub async fn get_instrument_by_cusip(
    client: &SchwabClient,
    params: GetInstrumentByCusipParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/instruments/{}", params.cusip_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
pub struct GetMarketHoursParams {
    pub markets: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

pub async fn get_market_hours(client: &SchwabClient, params: GetMarketHoursParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/markets"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetMarketHoursByMarketIdParams {
    #[serde(skip)]
    pub market_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

pub async fn get_market_hours_by_market_id(
    client: &SchwabClient,
    params: GetMarketHoursByMarketIdParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/markets/{}", params.market_id);
    client.get_json(&path, &params).await
}
