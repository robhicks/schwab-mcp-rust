use crate::error::SchwabApiError;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub token_type: String,
}

async fn post_token_form(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse, SchwabApiError> {
    let resp = http
        .post(format!("{oauth_base_url}/v1/oauth/token"))
        .basic_auth(client_id, Some(client_secret))
        .form(form)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        return Err(SchwabApiError::Api { status: status.as_u16(), detail });
    }
    Ok(resp.json::<TokenResponse>().await?)
}

pub async fn exchange_code(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<TokenResponse, SchwabApiError> {
    post_token_form(
        http,
        oauth_base_url,
        client_id,
        client_secret,
        &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)],
    )
    .await
}

pub async fn refresh_token(
    http: &reqwest::Client,
    oauth_base_url: &str,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<TokenResponse, SchwabApiError> {
    post_token_form(
        http,
        oauth_base_url,
        client_id,
        client_secret,
        &[("grant_type", "refresh_token"), ("refresh_token", refresh_token)],
    )
    .await
}
