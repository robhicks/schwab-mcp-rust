use crate::client::SchwabClient;
use crate::error::SchwabApiError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const BASE: &str = "/trader/v1";

#[derive(Debug, Serialize)]
pub struct GetAccountsParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_accounts(client: &SchwabClient, params: GetAccountsParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/accounts"), &params).await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountNumberHash {
    pub account_number: String,
    pub hash_value: String,
}

pub async fn get_account_numbers(client: &SchwabClient) -> Result<Vec<AccountNumberHash>, SchwabApiError> {
    let value = client.get_json(&format!("{BASE}/accounts/accountNumbers"), &()).await?;
    Ok(serde_json::from_value(value)?)
}

#[derive(Debug, Serialize)]
pub struct GetAccountParams {
    #[serde(skip)]
    pub account_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<String>,
}

pub async fn get_account(client: &SchwabClient, params: GetAccountParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}", params.account_number);
    client.get_json(&path, &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOrdersParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn get_orders(client: &SchwabClient, params: GetOrdersParams) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/orders"), &params).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetOrdersByAccountNumberParams {
    #[serde(skip)]
    pub account_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<i32>,
    pub from_entered_time: String,
    pub to_entered_time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub async fn get_orders_by_account_number(
    client: &SchwabClient,
    params: GetOrdersByAccountNumberParams,
) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders", params.account_number);
    client.get_json(&path, &params).await
}

pub struct PlaceOrderParams {
    pub account_number: String,
    pub order: Value,
}

pub async fn place_order(client: &SchwabClient, params: PlaceOrderParams) -> Result<Option<String>, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders", params.account_number);
    client.post_json_location(&path, &params.order).await
}

pub struct GetOrderParams {
    pub account_number: String,
    pub order_id: i64,
}

pub async fn get_order(client: &SchwabClient, params: GetOrderParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.get_json(&path, &()).await
}

pub struct CancelOrderParams {
    pub account_number: String,
    pub order_id: i64,
}

pub async fn cancel_order(client: &SchwabClient, params: CancelOrderParams) -> Result<(), SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.delete(&path).await
}

pub struct ReplaceOrderParams {
    pub account_number: String,
    pub order_id: i64,
    pub order: Value,
}

pub async fn replace_order(client: &SchwabClient, params: ReplaceOrderParams) -> Result<Option<String>, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/orders/{}", params.account_number, params.order_id);
    client.put_json_location(&path, &params.order).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetTransactionsParams {
    #[serde(skip)]
    pub account_number: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    pub types: String,
}

pub async fn get_transactions(client: &SchwabClient, params: GetTransactionsParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/transactions", params.account_number);
    client.get_json(&path, &params).await
}

pub struct GetTransactionParams {
    pub account_number: String,
    pub transaction_id: i64,
}

pub async fn get_transaction(client: &SchwabClient, params: GetTransactionParams) -> Result<Value, SchwabApiError> {
    let path = format!("{BASE}/accounts/{}/transactions/{}", params.account_number, params.transaction_id);
    client.get_json(&path, &()).await
}

pub async fn get_user_preference(client: &SchwabClient) -> Result<Value, SchwabApiError> {
    client.get_json(&format!("{BASE}/userPreference"), &()).await
}
