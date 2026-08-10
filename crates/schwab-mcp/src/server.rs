use crate::auth::schwab::SchwabAuthConfig;
use crate::auth::{AuthContext, CURRENT_AUTH};
use crate::storage::{SchwabTokenRow, Storage};
use rmcp::model::{CallToolRequestParams, CallToolResult, Content, PaginatedRequestParams, ServerCapabilities, ServerInfo};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use schwab_api::SchwabClient;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

/// How long a cached `account_number -> masked display value` map (see
/// `tools/trader.rs::account_display_map`) stays fresh before we re-fetch it from Schwab.
pub(crate) const ACCOUNT_MAP_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// One session's cached account-display map plus the `Instant` it was fetched at.
type AccountMapCacheEntry = (Instant, Arc<HashMap<String, String>>);

/// Cache of `account_display_map` results, keyed by `schwab_user_id`. See the field comment
/// on `SchwabTools::account_map_cache`.
pub(crate) type AccountMapCache = Arc<RwLock<HashMap<String, AccountMapCacheEntry>>>;

#[derive(Clone)]
pub struct SchwabTools {
    storage: Storage,
    schwab_config: SchwabAuthConfig,
    http: reqwest::Client,
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    // Keyed by `schwab_user_id`. Avoids re-fetching `get_account_numbers` from Schwab on
    // every single trader-tool invocation just to build the account-number scrubbing map —
    // see `tools/trader.rs::account_display_map`. No background eviction: entries are just
    // checked against `ACCOUNT_MAP_CACHE_TTL` on read and replaced when stale.
    pub(crate) account_map_cache: AccountMapCache,
}

impl SchwabTools {
    pub fn new(storage: Storage, schwab_config: SchwabAuthConfig) -> Self {
        Self {
            storage,
            schwab_config,
            http: crate::http_client::build_client(),
            // `#[tool_router(router = market_tool_router)]` and
            // `#[tool_router(router = trader_tool_router)]` live on the impl blocks in
            // tools/market.rs and tools/trader.rs, which actually carry the `#[tool]`
            // methods — this block only has `new`/`schwab_client_for_session`, so it stays
            // unannotated. Both routers are combined here so all 22 tools are reachable.
            tool_router: Self::market_tool_router() + Self::trader_tool_router(),
            account_map_cache: Arc::new(RwLock::new(HashMap::new())),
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

        Ok(SchwabClient::with_http(self.http.clone(), self.schwab_config.api_base_url.clone(), tokens.access_token))
    }

    /// Test-only accessor onto the tool router, used to assert that `#[tool]` methods are
    /// actually registered and discoverable through rmcp's real dispatch machinery (as opposed
    /// to just being callable as plain Rust methods). Not part of the production API surface.
    #[cfg(test)]
    pub(crate) fn tool_router(&self) -> &rmcp::handler::server::router::tool::ToolRouter<Self> {
        &self.tool_router
    }
}

impl ServerHandler for SchwabTools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            instructions: Some(
                "Access Charles Schwab brokerage account data (quotes, accounts, orders, transactions) for the \
                 account connected to this session."
                    .to_string(),
            ),
            ..Default::default()
        }
    }

    // Hand-expanded equivalent of `#[tool_handler]` (see rmcp_macros::tool_handler), with one
    // deliberate change to `call_tool`: `#[tool_handler]`'s generated body would dispatch
    // straight into `self.tool_router.call(tcc)`, and every `#[tool]` method (in tools/market.rs
    // and tools/trader.rs) resolves its caller's identity via `schwab_client_for_session`, which
    // reads the `CURRENT_AUTH` task-local set by the bearer-auth middleware (Task 14).
    //
    // That task-local doesn't reach here: `StreamableHttpService`/`LocalSessionManager` handle
    // an MCP session on one long-lived task spawned once at `initialize` time (see
    // `LocalSessionManager::create_session` in rmcp), which outlives — and is never nested
    // inside — the `.await` tree of any single HTTP request, so `CURRENT_AUTH.scope(ctx,
    // next.run(req))` in the middleware never covers it. Calling a tool this way previously
    // panicked on the task-local being unset, which (since the panic unwound the session's
    // request-serving task without ever answering the pending request) surfaced as the whole
    // request hanging forever rather than as a clean error.
    //
    // Per-request state *does* reach here another way: `rmcp` re-injects each HTTP request's
    // `http::request::Parts` (extensions and all) into the corresponding JSON-RPC message before
    // routing it to the session task, and exposes it on `context.extensions`. The bearer-auth
    // middleware stashes the `AuthContext` there too (`req.extensions_mut().insert(ctx)`), so we
    // recover it below and re-scope `CURRENT_AUTH` around the dispatch for this one call —
    // restoring exactly the task-local contract every `#[tool]` method already relies on.
    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        // Relies on axum and rmcp resolving to the same major version of the `http`
        // crate (currently unified at http 1.5.0, per Cargo.lock) for this TypeId
        // downcast to succeed. If a future independent version bump of either
        // dependency de-unifies that, every tool call will start failing with
        // "missing auth context for tool call" (a clean McpError, not silent
        // wrong-auth or a panic) — check Cargo.lock's `http` package entries first
        // if that happens.
        let auth_ctx = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<AuthContext>())
            .cloned()
            .ok_or_else(|| McpError::internal_error("missing auth context for tool call", None))?;
        let tcc = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        CURRENT_AUTH.scope(auth_ctx, self.tool_router.call(tcc)).await
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<rmcp::model::ListToolsResult, McpError> {
        Ok(rmcp::model::ListToolsResult { tools: self.tool_router.list_all(), meta: None, next_cursor: None })
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.tool_router.get(name).cloned()
    }
}

pub(crate) fn json_result(data: impl Serialize) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string(&data).map_err(to_mcp_error)?;
    Ok(CallToolResult::success(vec![Content::text(text)]))
}

/// Logs the full error detail (which can include e.g. `sqlx::Error` connection/DSN
/// detail, or upstream Schwab response bodies) at error level, but never forwards that
/// detail to the MCP client — only a generic message crosses the trust boundary.
pub(crate) fn to_mcp_error(err: impl std::fmt::Display) -> McpError {
    tracing::error!(error = %err, "tool call failed");
    McpError::internal_error("internal error", None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::schwab::SchwabAuthConfig;

    /// Guards against the `initialize` response omitting the `tools` capability. MCP
    /// clients gate `tools/list` on the server advertising this capability (see MCP
    /// spec: capabilities declare which endpoints a server supports) — with it unset,
    /// every `#[tool]` method stays correctly registered in `tool_router` but no
    /// compliant client ever calls `tools/list` to discover them, so the server appears
    /// to expose zero tools even though `call_tool`/`list_tools` both work fine if
    /// invoked directly.
    #[tokio::test]
    async fn get_info_advertises_the_tools_capability() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused/unused")
            .expect("connect_lazy does not require a live connection");
        let storage = Storage::from_pool(pool);
        let tools = SchwabTools::new(
            storage,
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: "https://example.com".into(),
                api_base_url: "https://example.com".into(),
                state_key: [5u8; 32],
            },
        );

        assert!(tools.get_info().capabilities.tools.is_some(), "server must advertise the tools capability or clients won't call tools/list");
    }
}
