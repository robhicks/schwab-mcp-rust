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

#[derive(Debug, Serialize)]
pub struct GetMoversParams {
    #[serde(skip)]
    pub symbol_id: String,
    pub sort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<i32>,
}

pub async fn get_movers(client: &SchwabClient, params: GetMoversParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/movers/{}", params.symbol_id);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOptionChainParams {
    pub symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike_count: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_underlying_quote: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volatility: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underlying_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interest_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_to_expiration: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exp_month: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entitlement: Option<String>,
}

pub async fn get_option_chain(client: &SchwabClient, params: GetOptionChainParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/chains"), &params).await
}

#[derive(Debug, Serialize)]
pub struct GetOptionExpirationChainParams {
    pub symbol: String,
}

pub async fn get_option_expiration_chain(
    client: &SchwabClient,
    params: GetOptionExpirationChainParams,
) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/expirationchain"), &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetPriceHistoryParams {
    pub symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_extended_hours_data: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_previous_close: Option<bool>,
}

pub async fn get_price_history(client: &SchwabClient, params: GetPriceHistoryParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/pricehistory"), &params).await
}
