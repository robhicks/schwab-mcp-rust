use crate::auth::schwab::SchwabAuthConfig;
use crate::auth::CURRENT_AUTH;
use crate::storage::{SchwabTokenRow, Storage};
use rmcp::model::{CallToolResult, Content, ServerInfo};
use rmcp::{tool_handler, ErrorData as McpError, ServerHandler};
use schwab_api::SchwabClient;
use serde::Serialize;

#[derive(Clone)]
pub struct SchwabTools {
    storage: Storage,
    schwab_config: SchwabAuthConfig,
    http: reqwest::Client,
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
}

impl SchwabTools {
    pub fn new(storage: Storage, schwab_config: SchwabAuthConfig) -> Self {
        Self {
            storage,
            schwab_config,
            http: reqwest::Client::new(),
            // `#[tool_router(router = market_tool_router)]` and
            // `#[tool_router(router = trader_tool_router)]` live on the impl blocks in
            // tools/market.rs and tools/trader.rs, which actually carry the `#[tool]`
            // methods — this block only has `new`/`schwab_client_for_session`, so it stays
            // unannotated. Both routers are combined here so all 22 tools are reachable.
            tool_router: Self::market_tool_router() + Self::trader_tool_router(),
        }
    }

    /// Resolves the calling MCP session's Schwab identity (via the `CURRENT_AUTH`
    /// task-local set by the bearer-auth middleware, Task 14) to a ready-to-use
    /// `SchwabClient`, refreshing the stored access token first if it expires
    /// within 5 minutes.
    pub(crate) async fn schwab_client_for_session(&self) -> Result<SchwabClient, McpError> {
        let schwab_user_id = CURRENT_AUTH.with(|ctx| ctx.schwab_user_id.clone());
        let mut tokens = self
            .storage
            .get_schwab_tokens(&schwab_user_id)
            .await
            .map_err(to_mcp_error)?
            .ok_or_else(|| McpError::internal_error("no Schwab tokens for this session".to_string(), None))?;

        if tokens.expires_at - chrono::Utc::now() < chrono::Duration::minutes(5) {
            let refreshed = schwab_api::token::refresh_token(
                &self.http,
                &self.schwab_config.oauth_base_url,
                &self.schwab_config.client_id,
                &self.schwab_config.client_secret,
                &tokens.refresh_token,
            )
            .await
            .map_err(to_mcp_error)?;

            tokens = SchwabTokenRow {
                schwab_user_id: schwab_user_id.clone(),
                access_token: refreshed.access_token,
                refresh_token: refreshed.refresh_token,
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(refreshed.expires_in),
            };
            self.storage.upsert_schwab_tokens(&tokens).await.map_err(to_mcp_error)?;
        }

        Ok(SchwabClient::new(self.schwab_config.api_base_url.clone(), tokens.access_token))
    }

    /// Test-only accessor onto the tool router, used to assert that `#[tool]` methods are
    /// actually registered and discoverable through rmcp's real dispatch machinery (as opposed
    /// to just being callable as plain Rust methods). Not part of the production API surface.
    #[cfg(test)]
    pub(crate) fn tool_router(&self) -> &rmcp::handler::server::router::tool::ToolRouter<Self> {
        &self.tool_router
    }
}

#[tool_handler]
impl ServerHandler for SchwabTools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            instructions: Some(
                "Access Charles Schwab brokerage account data (quotes, accounts, orders, transactions) for the \
                 account connected to this session."
                    .to_string(),
            ),
            ..Default::default()
        }
    }
}

pub(crate) fn json_result(data: impl Serialize) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string(&data).map_err(to_mcp_error)?;
    Ok(CallToolResult::success(vec![Content::text(text)]))
}

pub(crate) fn to_mcp_error(err: impl std::fmt::Display) -> McpError {
    McpError::internal_error(err.to_string(), None)
}
