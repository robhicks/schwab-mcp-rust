use crate::server::{json_result, to_mcp_error, SchwabTools};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetQuotesToolParams {
    /// Comma-separated ticker symbols, e.g. "AAPL,MSFT,SPY".
    pub symbols: String,
    /// Comma-separated fields to include, e.g. "quote,fundamental". Omit for the default field set.
    pub fields: Option<String>,
    /// Include indicative (delayed) quotes for symbols without a live quote.
    pub indicative: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetQuoteBySymbolIdToolParams {
    /// A single ticker symbol, e.g. "AAPL".
    pub symbol_id: String,
    /// Comma-separated fields to include, e.g. "quote,fundamental". Omit for the default field set.
    pub fields: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SearchInstrumentsToolParams {
    /// Symbol or search text, interpreted according to `projection`.
    pub symbol: String,
    /// Search mode: "symbol-search", "symbol-regex", "desc-search", "desc-regex", or "fundamental".
    pub projection: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetInstrumentByCusipToolParams {
    /// The 9-character CUSIP identifier of the instrument.
    pub cusip_id: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMarketHoursToolParams {
    /// Comma-separated market IDs, e.g. "equity,option,bond,future,forex".
    pub markets: String,
    /// Date to check, "YYYY-MM-DD". Omit for today.
    pub date: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMarketHoursByMarketIdToolParams {
    /// A single market ID, e.g. "equity", "option", "bond", "future", or "forex".
    pub market_id: String,
    /// Date to check, "YYYY-MM-DD". Omit for today.
    pub date: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMoversToolParams {
    /// Index symbol, e.g. "$SPX", "$COMPX", "$DJI".
    pub symbol_id: String,
    /// Sort direction/metric, e.g. "up", "down", "volume".
    pub sort: String,
    /// Mover window in minutes (e.g. 1, 5, 10, 30, 60). Omit for the server default.
    pub frequency: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOptionChainToolParams {
    /// The underlying ticker symbol, e.g. "AAPL".
    pub symbol: String,
    /// "CALL", "PUT", or "ALL". Omit for "ALL".
    pub contract_type: Option<String>,
    /// Number of strikes to return above and below the at-the-money price.
    pub strike_count: Option<i32>,
    pub include_underlying_quote: Option<bool>,
    /// Option strategy, e.g. "SINGLE", "COVERED", "VERTICAL". Omit for "SINGLE".
    pub strategy: Option<String>,
    /// Strike interval for spread strategies.
    pub interval: Option<f64>,
    /// Return only options at this exact strike price.
    pub strike: Option<f64>,
    /// Range filter relative to the underlying price, e.g. "ITM", "OTM", "ALL".
    pub range: Option<String>,
    /// Only include expirations on/after this date, "YYYY-MM-DD".
    pub from_date: Option<String>,
    /// Only include expirations on/before this date, "YYYY-MM-DD".
    pub to_date: Option<String>,
    pub volatility: Option<f64>,
    pub underlying_price: Option<f64>,
    pub interest_rate: Option<f64>,
    pub days_to_expiration: Option<i32>,
    /// Expiration month abbreviation, e.g. "JAN". Omit for all months.
    pub exp_month: Option<String>,
    /// "S" for standard or "NS" for non-standard contracts. Omit for both.
    pub option_type: Option<String>,
    pub entitlement: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetOptionExpirationChainToolParams {
    /// The underlying ticker symbol, e.g. "AAPL".
    pub symbol: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetPriceHistoryToolParams {
    /// The ticker symbol, e.g. "AAPL".
    pub symbol: String,
    /// Period unit: "day", "month", "year", or "ytd".
    pub period_type: Option<String>,
    /// Number of periods to return, valid range depends on `period_type`.
    pub period: Option<i32>,
    /// Candle unit: "minute", "daily", "weekly", or "monthly".
    pub frequency_type: Option<String>,
    /// Candle size within `frequency_type`, e.g. 1, 5, 10, 15, 30.
    pub frequency: Option<i32>,
    /// Start of the range, as epoch milliseconds. Omit to use `period`/`period_type` instead.
    pub start_date: Option<i64>,
    /// End of the range, as epoch milliseconds. Omit to use `period`/`period_type` instead.
    pub end_date: Option<i64>,
    pub need_extended_hours_data: Option<bool>,
    pub need_previous_close: Option<bool>,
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

    #[tool(description = "Detailed quote for a single symbol")]
    pub async fn get_quote_by_symbol_id(&self, Parameters(p): Parameters<GetQuoteBySymbolIdToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_quote_by_symbol_id(&client, schwab_api::market::GetQuoteBySymbolIdParams { symbol_id: p.symbol_id, fields: p.fields })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Search securities by symbol with fundamental data or projections")]
    pub async fn search_instruments(&self, Parameters(p): Parameters<SearchInstrumentsToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::search_instruments(&client, schwab_api::market::SearchInstrumentsParams { symbol: p.symbol, projection: p.projection })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Get instrument details by CUSIP")]
    pub async fn get_instrument_by_cusip(&self, Parameters(p): Parameters<GetInstrumentByCusipToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_instrument_by_cusip(&client, schwab_api::market::GetInstrumentByCusipParams { cusip_id: p.cusip_id })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Market operating hours across markets")]
    pub async fn get_market_hours(&self, Parameters(p): Parameters<GetMarketHoursToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_market_hours(&client, schwab_api::market::GetMarketHoursParams { markets: p.markets, date: p.date })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Market hours for one specific market")]
    pub async fn get_market_hours_by_market_id(&self, Parameters(p): Parameters<GetMarketHoursByMarketIdToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_market_hours_by_market_id(&client, schwab_api::market::GetMarketHoursByMarketIdParams { market_id: p.market_id, date: p.date })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Top movers for an index ($SPX, $COMPX, $DJI, etc.)")]
    pub async fn get_movers(&self, Parameters(p): Parameters<GetMoversToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_movers(&client, schwab_api::market::GetMoversParams { symbol_id: p.symbol_id, sort: p.sort, frequency: p.frequency })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Full options chain with Greeks")]
    pub async fn get_option_chain(&self, Parameters(p): Parameters<GetOptionChainToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_option_chain(&client, schwab_api::market::GetOptionChainParams {
            symbol: p.symbol, contract_type: p.contract_type, strike_count: p.strike_count,
            include_underlying_quote: p.include_underlying_quote, strategy: p.strategy, interval: p.interval,
            strike: p.strike, range: p.range, from_date: p.from_date, to_date: p.to_date, volatility: p.volatility,
            underlying_price: p.underlying_price, interest_rate: p.interest_rate, days_to_expiration: p.days_to_expiration,
            exp_month: p.exp_month, option_type: p.option_type, entitlement: p.entitlement,
        }).await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Option expiration dates for a symbol")]
    pub async fn get_option_expiration_chain(&self, Parameters(p): Parameters<GetOptionExpirationChainToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_option_expiration_chain(&client, schwab_api::market::GetOptionExpirationChainParams { symbol: p.symbol })
            .await.map_err(to_mcp_error)?;
        json_result(data)
    }

    #[tool(description = "Historical price data with period/frequency parameters")]
    pub async fn get_price_history(&self, Parameters(p): Parameters<GetPriceHistoryToolParams>) -> Result<CallToolResult, McpError> {
        let client = self.schwab_client_for_session().await?;
        let data = schwab_api::market::get_price_history(&client, schwab_api::market::GetPriceHistoryParams {
            symbol: p.symbol, period_type: p.period_type, period: p.period, frequency_type: p.frequency_type,
            frequency: p.frequency, start_date: p.start_date, end_date: p.end_date,
            need_extended_hours_data: p.need_extended_hours_data, need_previous_close: p.need_previous_close,
        }).await.map_err(to_mcp_error)?;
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

    #[sqlx::test(migrations = "./migrations")]
    async fn get_quote_by_symbol_id_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/AAPL/quotes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"AAPL": {}})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetQuoteBySymbolIdToolParams { symbol_id: "AAPL".into(), fields: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_quote_by_symbol_id(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_instruments_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/instruments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(SearchInstrumentsToolParams { symbol: "AAPL".into(), projection: "symbol-search".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.search_instruments(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_instrument_by_cusip_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/instruments/037833100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"instruments": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetInstrumentByCusipToolParams { cusip_id: "037833100".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_instrument_by_cusip(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_market_hours_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/markets"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMarketHoursToolParams { markets: "equity".into(), date: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_market_hours(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_market_hours_by_market_id_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/markets/equity"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMarketHoursByMarketIdToolParams { market_id: "equity".into(), date: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_market_hours_by_market_id(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_movers_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/movers/$SPX"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"screeners": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetMoversToolParams { symbol_id: "$SPX".into(), sort: "up".into(), frequency: None });
        let result = CURRENT_AUTH.scope(ctx, tools.get_movers(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_option_chain_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/chains"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"symbol": "AAPL"})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOptionChainToolParams {
            symbol: "AAPL".into(), contract_type: None, strike_count: None, include_underlying_quote: None,
            strategy: None, interval: None, strike: None, range: None, from_date: None, to_date: None,
            volatility: None, underlying_price: None, interest_rate: None, days_to_expiration: None,
            exp_month: None, option_type: None, entitlement: None,
        });
        let result = CURRENT_AUTH.scope(ctx, tools.get_option_chain(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_option_expiration_chain_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/expirationchain"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"expirationList": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetOptionExpirationChainToolParams { symbol: "AAPL".into() });
        let result = CURRENT_AUTH.scope(ctx, tools.get_option_expiration_chain(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn get_price_history_tool_works(pool: PgPool) {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/marketdata/v1/pricehistory"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"candles": []})))
            .mount(&server).await;
        let (tools, ctx) = tools_with_valid_session(pool, &server).await;
        let params = Parameters(GetPriceHistoryToolParams {
            symbol: "AAPL".into(), period_type: None, period: None, frequency_type: None, frequency: None,
            start_date: None, end_date: None, need_extended_hours_data: None, need_previous_close: None,
        });
        let result = CURRENT_AUTH.scope(ctx, tools.get_price_history(params)).await.unwrap();
        assert_eq!(result.is_error, Some(false));
    }
}
