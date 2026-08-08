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

#[derive(Debug, Clone, Deserialize)]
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
