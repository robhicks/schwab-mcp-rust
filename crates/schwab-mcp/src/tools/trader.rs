use crate::auth::CURRENT_AUTH;
use crate::server::{json_result, to_mcp_error, SchwabTools, ACCOUNT_MAP_CACHE_TTL};
use crate::tools::scrub::{build_account_display_map, scrub_account_identifiers};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use schwab_api::SchwabClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

// Untagged — `account_display_map` is a plain helper, not a `#[tool]`, so it doesn't
// need to live inside the `#[tool_router]`-annotated block below.
impl SchwabTools {
    /// Resolves the calling session's `account_number -> masked display value` map,
    /// reusing a cached copy (keyed by `schwab_user_id`, valid for
    /// `ACCOUNT_MAP_CACHE_TTL`) instead of calling Schwab's `getAccountNumbers` endpoint
    /// on every single trader-tool invocation. 9 of the 12 trader tools call this.
    pub(crate) async fn account_display_map(&self, client: &SchwabClient) -> Result<Arc<HashMap<String, String>>, McpError> {
        let schwab_user_id = CURRENT_AUTH.with(|ctx| ctx.schwab_user_id.clone());

        if let Some((cached_at, map)) = self.account_map_cache.read().await.get(&schwab_user_id) {
            if cached_at.elapsed() < ACCOUNT_MAP_CACHE_TTL {
                return Ok(map.clone());
            }
        }

        let accounts = schwab_api::trader::get_account_numbers(client).await.map_err(to_mcp_error)?;
        let map = Arc::new(build_account_display_map(&accounts));
        self.account_map_cache.write().await.insert(schwab_user_id, (Instant::now(), map.clone()));
        Ok(map)
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountsToolParams {
    /// Comma-separated fields to include, e.g. "positions". Omit for the default field set.
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountNumbersToolParams {}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAccountToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// Comma-separated fields to include, e.g. "positions". Omit for the default field set.
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrdersToolParams {
    /// Maximum number of orders to return. Omit for the server default.
    pub max_results: Option<i32>,
    /// Start of the date range, ISO-8601 with time and offset, e.g. "2024-01-01T00:00:00.000Z".
    pub from_entered_time: String,
    /// End of the date range, ISO-8601 with time and offset, e.g. "2024-03-01T00:00:00.000Z".
    pub to_entered_time: String,
    /// Filter by order status, e.g. "FILLED", "WORKING", "CANCELED". Omit for all statuses.
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrdersByAccountNumberToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// Maximum number of orders to return. Omit for the server default.
    pub max_results: Option<i32>,
    /// Start of the date range, ISO-8601 with time and offset, e.g. "2024-01-01T00:00:00.000Z".
    pub from_entered_time: String,
    /// End of the date range, ISO-8601 with time and offset, e.g. "2024-03-01T00:00:00.000Z".
    pub to_entered_time: String,
    /// Filter by order status, e.g. "FILLED", "WORKING", "CANCELED". Omit for all statuses.
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct PlaceOrderToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// The order request body, matching Schwab's order object schema (orderType, session,
    /// duration, orderLegCollection, etc.).
    pub order: Value,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOrderToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// The Schwab order ID.
    pub order_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CancelOrderToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// The Schwab order ID.
    pub order_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ReplaceOrderToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// The Schwab order ID to replace.
    pub order_id: i64,
    /// The replacement order request body, matching Schwab's order object schema.
    pub order: Value,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetTransactionsToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// Start of the date range, ISO-8601, e.g. "2024-01-01T00:00:00.000Z".
    pub start_date: String,
    /// End of the date range, ISO-8601, e.g. "2024-03-01T00:00:00.000Z".
    pub end_date: String,
    /// Filter to transactions involving this symbol. Omit for all symbols.
    pub symbol: Option<String>,
    /// Transaction type filter, e.g. "TRADE", "DIVIDEND_OR_INTEREST".
    pub types: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetTransactionToolParams {
    /// The account's hashValue from get_account_numbers — NOT the displayed/masked account number.
    pub account_number: String,
    /// The Schwab transaction (activity) ID.
    pub transaction_id: i64,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetUserPreferenceToolParams {}

#[derive(Debug, Serialize)]
struct OrderActionResult {
    location: Option<String>,
}

// All 12 trader `#[tool]` methods must live in this one block — same reason as
// Task 17's market tools: `#[tool_router]` only sees what's textually inside it.
#[tool_router(router = trader_tool_router, vis = "pub(crate)")]
impl SchwabTools {
    #[tool(description = "Get all accounts, with optional position fields")]
    pub async fn get_accounts(&self, Parameters(p): Parameters<GetAccountsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_accounts(&client, schwab_api::trader::GetAccountsParams { fields: p.fields })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get the account number to display-handle mapping")]
    pub async fn get_account_numbers(&self, Parameters(_p): Parameters<GetAccountNumbersToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let accounts = schwab_api::trader::get_account_numbers(&client).await.map_err(to_mcp_error)?;
        let map = build_account_display_map(&accounts);
        let mut data = serde_json::to_value(&accounts).map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get a single account by account number")]
    pub async fn get_account(&self, Parameters(p): Parameters<GetAccountToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_account(&client, schwab_api::trader::GetAccountParams { account_number: p.account_number, fields: p.fields })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get orders across all accounts with date filtering")]
    pub async fn get_orders(&self, Parameters(p): Parameters<GetOrdersToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_orders(&client, schwab_api::trader::GetOrdersParams {
            max_results: p.max_results, from_entered_time: p.from_entered_time, to_entered_time: p.to_entered_time, status: p.status,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get orders scoped to one account")]
    pub async fn get_orders_by_account_number(&self, Parameters(p): Parameters<GetOrdersByAccountNumberToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_orders_by_account_number(&client, schwab_api::trader::GetOrdersByAccountNumberParams {
            account_number: p.account_number, max_results: p.max_results, from_entered_time: p.from_entered_time, to_entered_time: p.to_entered_time, status: p.status,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Place a new order (experimental)")]
    pub async fn place_order(&self, Parameters(p): Parameters<PlaceOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let location = schwab_api::trader::place_order(&client, schwab_api::trader::PlaceOrderParams { account_number: p.account_number, order: p.order })
            .await.map_err(to_mcp_error)?;
        json_result(OrderActionResult { location })
    }

    #[tool(description = "Get an order by ID and account")]
    pub async fn get_order(&self, Parameters(p): Parameters<GetOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_order(&client, schwab_api::trader::GetOrderParams { account_number: p.account_number, order_id: p.order_id })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Cancel an order (experimental)")]
    pub async fn cancel_order(&self, Parameters(p): Parameters<CancelOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        schwab_api::trader::cancel_order(&client, schwab_api::trader::CancelOrderParams { account_number: p.account_number, order_id: p.order_id })
            .await.map_err(to_mcp_error)?;
        json_result(serde_json::json!({"cancelled": true}))
    }

    #[tool(description = "Modify an existing order (experimental)")]
    pub async fn replace_order(&self, Parameters(p): Parameters<ReplaceOrderToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let location = schwab_api::trader::replace_order(&client, schwab_api::trader::ReplaceOrderParams { account_number: p.account_number, order_id: p.order_id, order: p.order })
            .await.map_err(to_mcp_error)?;
        json_result(OrderActionResult { location })
    }

    #[tool(description = "Get transaction history, filterable by date/symbol/type")]
    pub async fn get_transactions(&self, Parameters(p): Parameters<GetTransactionsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_transactions(&client, schwab_api::trader::GetTransactionsParams {
            account_number: p.account_number, start_date: p.start_date, end_date: p.end_date, symbol: p.symbol, types: p.types,
        }).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get a single transaction")]
    pub async fn get_transaction(&self, Parameters(p): Parameters<GetTransactionToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_transaction(&client, schwab_api::trader::GetTransactionParams { account_number: p.account_number, transaction_id: p.transaction_id })
            .await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }

    #[tool(description = "Get user preferences and streamer connection info")]
    pub async fn get_user_preference(&self, Parameters(_p): Parameters<GetUserPreferenceToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let map = self.account_display_map(&client).await?;
        let mut data = schwab_api::trader::get_user_preference(&client).await.map_err(to_mcp_error)?;
        scrub_account_identifiers(&mut data, &map);
        json_result(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::schwab::SchwabAuthConfig;
    use crate::auth::{AuthContext, CURRENT_AUTH};
    use crate::storage::{SchwabTokenRow, Storage};
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn tools_with_valid_session(pool: PgPool, schwab_server: &MockServer) -> (SchwabTools, AuthContext) {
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
        (tools, AuthContext { schwab_user_id: "SCHWAB-USER-1".into() })
    }

    fn mount_account_numbers(server: &MockServer) -> impl std::future::Future<Output = ()> + '_ {
        Mock::given(method("GET"))
            .and(path("/trader/v1/accounts/accountNumbers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"accountNumber": "12345678", "hashValue": "HASH123"}
            ])))
            .mount(server)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_accounts_scrubs_real_account_number(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET"))
            .and(path("/trader/v1/accounts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"securitiesAccount": {"accountNumber": "12345678", "type": "MARGIN"}}
            ])))
            .mount(&server)
            .await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;

        let params = Parameters(GetAccountsToolParams { fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_accounts(params)).await.unwrap();

        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
        assert!(!text.text.contains("12345678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_account_numbers_scrubs_real_number_but_keeps_hash(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;

        let params = Parameters(GetAccountNumbersToolParams {});
        let result = CURRENT_AUTH.scope(ctx, tools.get_account_numbers(params)).await.unwrap();

        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
        assert!(!text.text.contains("12345678"));
        assert!(text.text.contains("HASH123"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_account_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"securitiesAccount": {"accountNumber": "12345678"}})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetAccountToolParams { account_number: "HASH123".into(), fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_account(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_orders_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrdersToolParams { max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_orders(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_orders_by_account_number_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrdersByAccountNumberToolParams { account_number: "HASH123".into(), max_results: None, from_entered_time: "2026-01-01T00:00:00Z".into(), to_entered_time: "2026-02-01T00:00:00Z".into(), status: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_orders_by_account_number(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn place_order_tool_returns_location(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/trader/v1/accounts/HASH123/orders"))
            .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/42"))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(PlaceOrderToolParams { account_number: "HASH123".into(), order: serde_json::json!({"orderType": "MARKET"}) });
        let result = CURRENT_AUTH.scope(ctx, tools.place_order(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("orders/42"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_order_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"orderId": 42, "accountNumber": "12345678"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOrderToolParams { account_number: "HASH123".into(), order_id: 42 });
        let result = CURRENT_AUTH.scope(ctx, tools.get_order(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cancel_order_tool_acknowledges(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("DELETE")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(CancelOrderToolParams { account_number: "HASH123".into(), order_id: 42 });
        let result = CURRENT_AUTH.scope(ctx, tools.cancel_order(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn replace_order_tool_returns_location(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("PUT")).and(path("/trader/v1/accounts/HASH123/orders/42"))
            .respond_with(ResponseTemplate::new(201).insert_header("Location", "/trader/v1/accounts/HASH123/orders/43"))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(ReplaceOrderToolParams { account_number: "HASH123".into(), order_id: 42, order: serde_json::json!({"orderType": "LIMIT"}) });
        let result = CURRENT_AUTH.scope(ctx, tools.replace_order(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("orders/43"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_transactions_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/transactions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([{"accountNumber": "12345678"}])))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetTransactionsToolParams { account_number: "HASH123".into(), start_date: "2026-01-01T00:00:00Z".into(), end_date: "2026-02-01T00:00:00Z".into(), symbol: None, types: "TRADE".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_transactions(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_transaction_tool_scrubs_output(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/accounts/HASH123/transactions/999"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"activityId": 999, "accountNumber": "12345678"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetTransactionToolParams { account_number: "HASH123".into(), transaction_id: 999 });
        let result = CURRENT_AUTH.scope(ctx, tools.get_transaction(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_user_preference_tool_scrubs_streamer_info(pool: PgPool) {
        let server = MockServer::start().await;
        mount_account_numbers(&server).await;
        Mock::given(method("GET")).and(path("/trader/v1/userPreference"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accounts": [{"accountNumber": "12345678"}], "streamerInfo": [], "offers": []
            })))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetUserPreferenceToolParams {});
        let result = CURRENT_AUTH.scope(ctx, tools.get_user_preference(params)).await.unwrap();
        let rmcp::model::RawContent::Text(text) = &result.content[0].raw else { panic!("expected text content") };
        assert!(text.text.contains("****5678"));
    }
}
