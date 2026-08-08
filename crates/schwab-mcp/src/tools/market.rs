use crate::server::{json_result, to_mcp_error, SchwabTools};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetQuotesToolParams {
    pub symbols: String,
    pub fields: Option<String>,
    pub indicative: Option<bool>,
}

#[tool_router(router = market_tool_router, vis = "pub(crate)")]
impl SchwabTools {
    #[tool(description = "Real-time quotes for multiple symbols")]
    pub async fn get_quotes(&self, Parameters(p): Parameters<GetQuotesToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_quotes(
            &client,
            schwab_api::market::GetQuotesParams { symbols: p.symbols, fields: p.fields, indicative: p.indicative },
        )
        .await
        .map_err(to_mcp_error)?;
        json_result(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AuthContext, CURRENT_AUTH};
    use crate::storage::{SchwabTokenRow, Storage};
    use crate::auth::schwab::SchwabAuthConfig;
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quotes_returns_schwab_data_for_the_current_session(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/marketdata/v1/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {"quote": {}}})))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "valid-at".into(),
                refresh_token: "valid-rt".into(),
                expires_at: Utc::now() + Duration::minutes(20),
            })
            .await
            .unwrap();

        let tools = SchwabTools::new(
            storage,
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );

        let ctx = AuthContext { schwab_user_id: "SCHWAB-USER-1".into() };
        let params = Parameters(GetQuotesToolParams { symbols: "AAPL".into(), fields: None, indicative: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_quotes(params)).await.unwrap();

        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quotes_refreshes_a_token_expiring_soon(pool: PgPool) {
        let schwab_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "fresh-at", "refresh_token": "fresh-rt", "expires_in": 1800, "token_type": "Bearer"
            })))
            .mount(&schwab_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/marketdata/v1/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
            .mount(&schwab_server)
            .await;

        let storage = Storage::from_pool(pool);
        storage
            .upsert_schwab_tokens(&SchwabTokenRow {
                schwab_user_id: "SCHWAB-USER-1".into(),
                access_token: "stale-at".into(),
                refresh_token: "stale-rt".into(),
                expires_at: Utc::now() + Duration::minutes(2),
            })
            .await
            .unwrap();

        let tools = SchwabTools::new(
            storage.clone(),
            SchwabAuthConfig {
                client_id: "schwab-cid".into(),
                client_secret: "schwab-secret".into(),
                redirect_uri: "https://our-server.example.com/schwab/callback".into(),
                oauth_base_url: schwab_server.uri(),
                api_base_url: schwab_server.uri(),
                state_key: [5u8; 32],
            },
        );

        let ctx = AuthContext { schwab_user_id: "SCHWAB-USER-1".into() };
        let params = Parameters(GetQuotesToolParams { symbols: "AAPL".into(), fields: None, indicative: None });
        CURRENT_AUTH.scope(ctx, tools.get_quotes(params)).await.unwrap();

        let updated = storage.get_schwab_tokens("SCHWAB-USER-1").await.unwrap().unwrap();
        assert_eq!(updated.access_token, "fresh-at");
    }

    /// Proves `get_quotes` is registered in `SchwabTools`'s actual `ToolRouter<SchwabTools>`
    /// (the one built by `#[tool_router(router = market_tool_router, ...)]` and consulted by
    /// rmcp's real `ServerHandler::list_tools`/`call_tool` dispatch), not just callable as a
    /// plain Rust method — which is all the two tests above exercise. Uses `connect_lazy` for
    /// the pool so this test needs no live Postgres connection: only route *registration* is
    /// being checked, nothing here ever issues a query.
    #[tokio::test]
    async fn get_quotes_is_registered_and_discoverable_through_the_tool_router() {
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

        assert!(tools.tool_router().has_route("get_quotes"));

        let registered_names: Vec<String> =
            tools.tool_router().list_all().into_iter().map(|t| t.name.to_string()).collect();
        assert!(registered_names.contains(&"get_quotes".to_string()));
    }
}
