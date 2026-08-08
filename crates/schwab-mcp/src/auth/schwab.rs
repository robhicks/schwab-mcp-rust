use crate::auth::state::{decode_and_verify_state, OAuthState};
use crate::auth::util::generate_random_token;
use crate::auth::AuthError;
use crate::storage::{OAuthCode, Storage};
use chrono::{Duration, Utc};

#[derive(Debug, Clone)]
pub struct SchwabAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub oauth_base_url: String,
    pub api_base_url: String,
    pub state_key: [u8; 32],
}

pub struct SchwabCallbackResult {
    pub oauth_code: String,
    pub redirect_uri: String,
    pub mcp_client_state: Option<String>,
}

/// Called by the `/oauth/authorize` route (Task 13) once the user has approved
/// the MCP client; `encoded_state` carries that client's client_id/redirect_uri/
/// code_challenge/state through the Schwab round trip.
pub fn build_schwab_authorize_url(config: &SchwabAuthConfig, encoded_state: &str) -> String {
    let mut url = url::Url::parse(&format!("{}/v1/oauth/authorize", config.oauth_base_url)).expect("valid base url");
    url.query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &config.redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("state", encoded_state);
    url.to_string()
}

pub async fn handle_schwab_callback(
    config: &SchwabAuthConfig,
    storage: &Storage,
    http: &reqwest::Client,
    code: &str,
    state_param: &str,
) -> Result<SchwabCallbackResult, AuthError> {
    let state: OAuthState = decode_and_verify_state(&config.state_key, state_param)?;

    let tokens = schwab_api::token::exchange_code(
        http,
        &config.oauth_base_url,
        &config.client_id,
        &config.client_secret,
        code,
        &config.redirect_uri,
    )
    .await?;

    let schwab_client = schwab_api::SchwabClient::new(config.api_base_url.clone(), tokens.access_token.clone());
    let preference = schwab_api::trader::get_user_preference(&schwab_client).await?;
    let schwab_user_id = preference["streamerInfo"][0]["schwabClientCustomerId"]
        .as_str()
        .ok_or_else(|| AuthError::SchwabResponseShape(
            "missing streamerInfo[0].schwabClientCustomerId in getUserPreference response".to_string(),
        ))?
        .to_string();

    storage
        .upsert_schwab_tokens(&crate::storage::SchwabTokenRow {
            schwab_user_id: schwab_user_id.clone(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: Utc::now() + Duration::seconds(tokens.expires_in),
        })
        .await?;

    let oauth_code = generate_random_token(32);
    storage
        .insert_oauth_code(&OAuthCode {
            code: oauth_code.clone(),
            client_id: state.client_id,
            redirect_uri: state.redirect_uri.clone(),
            code_challenge: state.code_challenge,
            schwab_user_id,
            expires_at: Utc::now() + Duration::minutes(10),
        })
        .await?;

    Ok(SchwabCallbackResult { oauth_code, redirect_uri: state.redirect_uri, mcp_client_state: state.mcp_client_state })
}
